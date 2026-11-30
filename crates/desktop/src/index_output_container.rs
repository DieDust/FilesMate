//! One private, identity-bound output container per explicitly chosen storage
//! directory. Created before any scan, shared by later queued sources, and reused
//! only from the current profile's exact identity-bound receipt. Never deletes.
use super::selected_output_identity::SelectedOutput;
use std::{path::PathBuf,io::{Read,Write},process::{Command,Stdio},os::windows::process::CommandExt,sync::atomic::{AtomicBool,Ordering}};
use sha2::{Digest,Sha256};
struct Session{storage:SelectedOutput,container:Option<SelectedOutput>,_keepalive:std::sync::mpsc::Sender<()>}
static SESSION:std::sync::OnceLock<std::sync::Mutex<Option<Session>>>=std::sync::OnceLock::new();
fn same_storage(a:&SelectedOutput,b:&SelectedOutput)->bool{a.serial64==b.serial64&&a.id==b.id&&super::same_root(&a.path,&b.path)}
fn lock_session(storage:&SelectedOutput)->Result<std::sync::MutexGuard<'static,Option<Session>>,String>{let mut session=SESSION.get_or_init(||std::sync::Mutex::new(None)).lock().map_err(|_|"输出容器会话状态不可用")?;if let Some(existing)=session.as_ref(){if !same_storage(&existing.storage,storage){return Err("本次应用已有固定索引输出容器，不能更换位置或创建第二个容器；未改动已有索引".into())}}else{let keepalive=super::output_volume_lease::acquire(storage.serial64)?;*session=Some(Session{storage:storage.clone(),container:None,_keepalive:keepalive});}Ok(session)}
fn bind_session(session:&mut Option<Session>,container:&SelectedOutput)->Result<(),String>{let current=session.as_mut().ok_or("输出容器会话缺失")?;if current.container.as_ref().is_some_and(|old|old!=container){return Err("本次应用的输出容器身份发生变化，未采用第二个容器".into())}current.container=Some(container.clone());Ok(())}
#[derive(Clone,serde::Serialize,serde::Deserialize)]pub(super) struct Container{pub storage:SelectedOutput,pub parent:SelectedOutput,pub nonce:String}
fn valid_nonce(s:&str)->bool{s.len()==32&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))&&s.bytes().any(|b|b!=b'0')}
fn valid_binding(c:&Container,s:&SelectedOutput)->bool{c.storage.serial64==s.serial64&&c.storage.id==s.id&&super::same_root(&c.storage.path,&s.path)&&c.parent.path.parent().is_some_and(|p|super::same_root(p,&s.path))&&c.parent.path.file_name().and_then(|s|s.to_str()).is_some_and(valid_nonce)&&valid_nonce(&c.nonce)}
fn receipt_path(storage:&SelectedOutput)->Result<PathBuf,String>{let bytes=serde_json::to_vec(&(storage.serial64,&storage.id)).map_err(|_|"输出目录身份无法编码")?;let key=format!("{:x}",Sha256::digest(bytes));
 #[cfg(test)]if let Some(root)=std::env::var_os("FM_CONTAINER_TEST_RECEIPTS"){return Ok(PathBuf::from(root).join(format!("index-output-container-{key}.json")))}
 Ok(crate::lertaro_startup::compound_selection_path()?.with_file_name(format!("index-output-container-{key}.json")))}
fn read_bounded(file:impl Read,limit:u64)->Result<Vec<u8>,String>{let mut bytes=Vec::new();file.take(limit+1).read_to_end(&mut bytes).map_err(|_|"输出容器回执读取失败")?;if bytes.len()as u64>limit{return Err("输出容器回执过大".into())}Ok(bytes)}
fn helper_exe()->Result<PathBuf,String>{
 #[cfg(test)]if let Some(path)=std::env::var_os("FM_CONTAINER_TEST_HELPER"){return Ok(PathBuf::from(path))}
 Ok(std::env::current_exe().map_err(|_|"应用路径不可用")?.parent().ok_or("应用路径不可用")?.join(r"companions\lertaro-live\FilesMate.Lertaro.SourceCapture.exe"))
}
pub(super) fn get_or_create(storage:&SelectedOutput,cancel:&AtomicBool)->Result<Container,String>{
 storage.revalidate()?;if cancel.load(Ordering::Acquire){return Err("已取消，未创建输出容器".into())}
 let mut session=lock_session(storage)?;let receipt=receipt_path(storage)?;
 match std::fs::File::open(&receipt){
  Ok(file)=>{let saved:Container=serde_json::from_slice(&read_bounded(file,16384)?).map_err(|_|"已保存输出容器记录无效，未另建或改用其他位置")?;if !valid_binding(&saved,storage){return Err("已保存输出容器与所选目录身份不符，未改动索引".into())}let _pins=super::pin_output_root(&saved.parent.path)?;saved.parent.revalidate()?;bind_session(&mut session,&saved.parent)?;return Ok(saved)},
  Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{if session.as_ref().is_some_and(|s|s.container.is_some()){return Err("已绑定容器的回执缺失，未创建替代容器".into())}},Err(_)=>return Err("无法读取输出容器记录，未创建新容器".into())
 }
 let target=storage.path.join(super::guid()?);let nonce=super::guid()?;
 let(owner_pid,owner_creation)=super::output_volume_lease::owner_identity()?;let body=serde_json::to_vec(&serde_json::json!({"OutputLeaseOwnerPid":owner_pid,"OutputLeaseOwnerCreationTime":owner_creation,"Parent":storage.path,"ParentSerial64":storage.serial64,"ParentId":storage.id,"ContainerPath":target,"Nonce":nonce})).map_err(|_|"输出容器请求无法编码")?;
 let exe=helper_exe()?;
 let mut child=Command::new(exe).arg("--create-output-container").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(0x08000000).spawn().map_err(|_|"无法启动普通权限输出容器准备程序")?;
 let stdout=child.stdout.take().unwrap();let stderr=child.stderr.take().unwrap();let output=std::thread::spawn(move||read_bounded(stdout,16384));let errors=std::thread::spawn(move||read_bounded(stderr,4096));
 let input=child.stdin.take().unwrap().write_all(&body);let status=loop{match child.wait(){Ok(status)=>break status,Err(_)=>std::thread::sleep(std::time::Duration::from_millis(100))}};
 let data=output.join().map_err(|_|"输出容器回执线程失败")??;let _errors=errors.join().map_err(|_|"输出容器错误线程失败")??;
 input.map_err(|_|"输出容器请求未完整提交")?;if !status.success(){return Err("所选位置未通过普通权限、NTFS、身份或安全目录校验；未扫描，未回退系统盘".into())}
 let v:serde_json::Value=serde_json::from_slice(&data).map_err(|_|"输出容器回执格式无效")?;
 if v["Parent"].as_str().map(PathBuf::from).as_ref()!=Some(&target)||v["Nonce"].as_str()!=Some(nonce.as_str()){return Err("输出容器回执与授权目标不符".into())}
 let parent=SelectedOutput{path:target,serial64:v["ParentSerial64"].as_u64().ok_or("输出容器完整卷标识缺失")?,id:v["ParentId"].as_str().ok_or("输出容器完整文件标识缺失")?.to_owned()};let created=Container{storage:storage.clone(),parent,nonce};
 if !valid_binding(&created,storage){return Err("新输出容器身份无效".into())}storage.revalidate()?;let _pins=super::pin_output_root(&created.parent.path)?;created.parent.revalidate()?;
 // Do not overwrite a receipt appearing concurrently. No scan can start unless
 // the exact reusable container binding was safely recorded for this profile.
 let bytes=serde_json::to_vec(&created).map_err(|_|"无法保存输出容器身份")?;let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(&receipt).map_err(|_|"输出容器回执未保存，未开始扫描；新目录保留")?;file.write_all(&bytes).and_then(|_|file.sync_all()).map_err(|_|"输出容器回执写入失败，未开始扫描")?;
 bind_session(&mut session,&created.parent)?;if cancel.load(Ordering::Acquire){return Err("已取消；安全输出容器已记录，但未开始扫描".into())}Ok(created)
}
#[cfg(test)]mod tests{use super::*;
 fn storage()->SelectedOutput{SelectedOutput{path:r"E:\".into(),serial64:7,id:"9".into()}}
 #[test]fn container_is_only_direct_new_guid_child_of_exact_storage(){let s=storage();let c=Container{storage:s.clone(),parent:SelectedOutput{path:s.path.join("1".repeat(32)),serial64:7,id:"10".into()},nonce:"2".repeat(32)};assert!(valid_binding(&c,&s));let mut other=s.clone();other.path=r"E:\another".into();other.id="11".into();assert!(!same_storage(&s,&other));let mut bad=c.clone();bad.parent.path=r"E:\other\11111111111111111111111111111111".into();assert!(!valid_binding(&bad,&s));let mut changed=s.clone();changed.serial64^=1u64<<40;assert!(!valid_binding(&c,&changed));let mut bad=c;bad.nonce="0".repeat(32);assert!(!valid_binding(&bad,&s));}
}

#[cfg(test)]mod real_helper_tests{use super::*;
 #[test]#[ignore="requires exact frozen trusted helper and fresh isolated fixture env; no scanning or UAC"]
 fn ordinary_container_create_reuse_cancel_and_corrupt_receipt_never_scan(){
  let storage_path=PathBuf::from(std::env::var_os("FM_CONTAINER_TEST_STORAGE").expect("isolated fixture required"));assert_eq!(std::fs::read_dir(&storage_path).unwrap().count(),0);let storage=SelectedOutput::capture(&storage_path).unwrap();let _pins=super::super::pin_output_root(&storage.path).unwrap();let cancel=AtomicBool::new(false);
  let created=get_or_create(&storage,&cancel).unwrap();assert!(valid_binding(&created,&storage));created.parent.revalidate().unwrap();assert!(created.parent.path.join("INDEX-CONTAINER-V1").is_file());assert_eq!(std::fs::read_dir(&storage_path).unwrap().count(),1);
  let again=get_or_create(&storage,&cancel).unwrap();assert_eq!(created.parent,again.parent);assert_eq!(created.nonce,again.nonce);cancel.store(true,Ordering::Release);assert!(get_or_create(&storage,&cancel).is_err());assert_eq!(std::fs::read_dir(&storage_path).unwrap().count(),1);cancel.store(false,Ordering::Release);
  let receipt=receipt_path(&storage).unwrap();let saved=std::fs::read(&receipt).unwrap();std::fs::write(&receipt,b"invalid fixture receipt").unwrap();assert!(get_or_create(&storage,&cancel).is_err());assert_eq!(std::fs::read_dir(&storage_path).unwrap().count(),1);std::fs::write(receipt,saved).unwrap();
  assert!(std::fs::read_dir(&created.parent.path).unwrap().all(|entry|{let entry=entry.unwrap();entry.file_type().unwrap().is_file()&&!entry.path().extension().is_some_and(|e|e=="idx")}));
 }
}
