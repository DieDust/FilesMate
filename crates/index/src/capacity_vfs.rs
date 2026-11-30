//! Isolated candidate, NOT installed in production. Native unix/win32 only.
//! Keeps the real file layout, locks, reads, sync and close implementation.
//! Optional file controls fail closed (NOTFOUND); mmap and batch atomic disabled.
use rusqlite::ffi as f;
use crate::capacity_space::{Sampler,Binding,Volume,Error,io_guard::{BoundFile,IoGate,Mutation,Phase,Failure}};
use std::{collections::HashMap,ffi::{CStr,CString,c_char,c_int,c_void},path::{Path,PathBuf},sync::{Arc,Mutex,OnceLock,atomic::{AtomicU64,Ordering}}};
#[cfg(test)]
#[path="capacity_vfs_fault.rs"]
pub(crate) mod faults;
struct DynSampler(Box<dyn Sampler+Send>);
impl Sampler for DynSampler {fn bind(&mut self,p:&Path)->Result<Binding,Error>{self.0.bind(p)}fn available(&mut self,v:&Volume)->Result<u64,Error>{self.0.available(v)}}
struct State{parent:usize,sampler:Mutex<DynSampler>,temp:PathBuf,normal:u64,recovery:u64,unit:u64}
struct File{original:usize,state:Arc<State>,bound:BoundFile,actual_path:PathBuf,shm:Option<BoundFile>,_temporary_name:Option<CString>}
static VFS:OnceLock<Mutex<HashMap<usize,Arc<State>>>>=OnceLock::new();
static FILE:OnceLock<Mutex<HashMap<usize,Arc<File>>>>=OnceLock::new();
static COUNTER:AtomicU64=AtomicU64::new(0);
fn files()->&'static Mutex<HashMap<usize,Arc<File>>>{FILE.get_or_init(||Mutex::new(HashMap::new()))}
fn entry(p:*mut f::sqlite3_file)->Arc<File>{files().lock().unwrap().get(&(p as usize)).unwrap().clone()}
fn rc(error:Error)->c_int{if matches!(error,Error::Space{..}){f::SQLITE_FULL}else{f::SQLITE_IOERR}}
fn boundary(work:impl FnOnce()->c_int)->c_int{std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or(f::SQLITE_IOERR)}
impl File{unsafe fn io(&self)->&f::sqlite3_io_methods{unsafe{&*(self.original as *const f::sqlite3_io_methods)}}}
fn phase()->Phase{match crate::guarded_sql::current_io_phase(){crate::guarded_sql::IoPhase::Rollback=>Phase::Rollback,crate::guarded_sql::IoPhase::Commit=>Phase::Commit,_=>Phase::Normal}}
fn admit(file:&File,bound:&BoundFile,measure:impl FnOnce()->Result<u64,c_int>,mutation:Mutation,work:impl FnOnce()->c_int)->c_int{
 let mut sampler=match file.state.sampler.lock(){Ok(s)=>s,Err(_)=>return f::SQLITE_IOERR};
 match IoGate::global().run_measured(&mut *sampler,bound,measure,mutation,phase(),file.state.normal,file.state.recovery,file.state.unit,||{let n=work();if n==f::SQLITE_OK{Ok(())}else{Err(n)}}){Ok(())=>f::SQLITE_OK,Err(Failure::Admission(e))=>rc(e),Err(Failure::Delegate(n))=>n}
}
unsafe fn extent(p:*mut f::sqlite3_file,file:&File)->Result<u64,c_int>{unsafe{let mut n=0;let code=file.io().xFileSize.unwrap()(p,&mut n);if code!=f::SQLITE_OK{Err(code)}else{u64::try_from(n).map_err(|_|f::SQLITE_IOERR_FSTAT)}}}
unsafe extern "C" fn write(p:*mut f::sqlite3_file,b:*const c_void,n:c_int,o:i64)->c_int{boundary(||unsafe{let file=entry(p);if n<0||o<0{return f::SQLITE_IOERR_WRITE}admit(&file,&file.bound,||extent(p,&file),Mutation::Write{offset:o as u64,length:n as u64},||{
 #[cfg(test)] let result=faults::write(&file.actual_path,crate::guarded_sql::current_io_phase(),||file.io().xWrite.unwrap()(p,b,n,o));
 #[cfg(not(test))] let result=file.io().xWrite.unwrap()(p,b,n,o);
 result
})})}
#[cfg(test)]
unsafe extern "C" fn sync(p:*mut f::sqlite3_file,flags:c_int)->c_int{boundary(||unsafe{
 let file=entry(p);
 faults::sync(&file.actual_path,crate::guarded_sql::current_io_phase(),||match file.io().xSync{Some(native)=>native(p,flags),None=>f::SQLITE_IOERR_FSYNC})
})}
unsafe extern "C" fn truncate(p:*mut f::sqlite3_file,n:i64)->c_int{boundary(||unsafe{let file=entry(p);if n<0{return f::SQLITE_IOERR_TRUNCATE}admit(&file,&file.bound,||extent(p,&file),Mutation::Truncate{new_size:n as u64},||file.io().xTruncate.unwrap()(p,n))})}
unsafe extern "C" fn shm(p:*mut f::sqlite3_file,region:c_int,size:c_int,extend:c_int,out:*mut *mut c_void)->c_int{boundary(||unsafe{let file=entry(p);if region<0||size<=0{return f::SQLITE_IOERR_SHMMAP}let bound=match &file.shm{Some(b)=>b,None=>return f::SQLITE_IOERR_SHMMAP};let measure=||match std::fs::symlink_metadata(&bound.path){Ok(m)if m.is_file()&&!m.file_type().is_symlink()=>Ok(m.len()),Err(e)if e.kind()==std::io::ErrorKind::NotFound=>Ok(0),_=>Err(f::SQLITE_IOERR_SHMMAP)};admit(&file,bound,measure,Mutation::ShmMap{region:region as u64,region_size:size as u64,extend:extend!=0},||file.io().xShmMap.unwrap()(p,region,size,extend,out))})}
unsafe extern "C" fn close(p:*mut f::sqlite3_file)->c_int{boundary(||unsafe{let file=files().lock().unwrap().remove(&(p as usize)).unwrap();let ours=(*p).pMethods;(*p).pMethods=file.original as *const f::sqlite3_io_methods;let result=file.io().xClose.unwrap()(p);drop(Box::from_raw(ours as *mut f::sqlite3_io_methods));result})}
unsafe extern "C" fn control(_p:*mut f::sqlite3_file,_op:c_int,_arg:*mut c_void)->c_int{f::SQLITE_NOTFOUND}
unsafe extern "C" fn characteristics(p:*mut f::sqlite3_file)->c_int{boundary(||unsafe{entry(p).io().xDeviceCharacteristics.unwrap()(p)&!f::SQLITE_IOCAP_BATCH_ATOMIC})}
unsafe extern "C" fn fetch(_p:*mut f::sqlite3_file,_o:i64,_n:c_int,out:*mut *mut c_void)->c_int{unsafe{*out=std::ptr::null_mut()};f::SQLITE_OK}
unsafe extern "C" fn unfetch(_p:*mut f::sqlite3_file,_o:i64,_b:*mut c_void)->c_int{f::SQLITE_OK}
fn named_path(name:*const c_char)->Result<PathBuf,c_int>{let s=unsafe{CStr::from_ptr(name)}.to_str().map_err(|_|f::SQLITE_CANTOPEN)?;let p=PathBuf::from(s);if !p.is_absolute(){return Err(f::SQLITE_CANTOPEN)}Ok(p)}
unsafe extern "C" fn open(v:*mut f::sqlite3_vfs,name:*const c_char,p:*mut f::sqlite3_file,mut flags:c_int,out:*mut c_int)->c_int{boundary(||unsafe{
 (*p).pMethods=std::ptr::null();
 let state=VFS.get().unwrap().lock().unwrap().get(&(v as usize)).unwrap().clone();
 // Preserve SQLite-owned filename + URI suffix untouched for native delegate.
 // Guarded SQL must reject vfs= before SQLite dispatches to another VFS.
 if flags&f::SQLITE_OPEN_URI!=0 {
  if name.is_null()||flags&f::SQLITE_OPEN_READONLY==0||flags&(f::SQLITE_OPEN_READWRITE|f::SQLITE_OPEN_CREATE)!=0{return f::SQLITE_CANTOPEN}
  let mode=f::sqlite3_uri_parameter(name,c"mode".as_ptr());if mode.is_null()||CStr::from_ptr(mode).to_bytes()!=b"ro"{return f::SQLITE_CANTOPEN}
  let mut n=0;loop{let key=f::sqlite3_uri_key(name,n);if key.is_null(){break}if CStr::from_ptr(key).to_bytes()!=b"mode"{return f::SQLITE_CANTOPEN}n+=1;}
 }
 let temporary=if name.is_null(){let path=state.temp.join(format!("sqlite-owned-{}-{}",std::process::id(),COUNTER.fetch_add(1,Ordering::SeqCst)));let s=match path.to_str().and_then(|s|CString::new(s).ok()){Some(s)=>s,None=>return f::SQLITE_CANTOPEN};flags|=f::SQLITE_OPEN_CREATE|f::SQLITE_OPEN_EXCLUSIVE|f::SQLITE_OPEN_DELETEONCLOSE;Some(s)}else{None};
 let actual=temporary.as_ref().map_or(name,|s|s.as_ptr());let path=match named_path(actual){Ok(p)=>p,Err(e)=>return e};
 let bound=match state.sampler.lock(){Ok(mut s)=>match BoundFile::new(&mut *s,if flags&f::SQLITE_OPEN_DELETEONCLOSE!=0{match path.parent(){Some(p)=>p.to_path_buf(),None=>return f::SQLITE_CANTOPEN}}else{path.clone()}){Ok(b)=>b,Err(e)=>return rc(e)},Err(_)=>return f::SQLITE_IOERR};
 let shm=if flags&f::SQLITE_OPEN_MAIN_DB!=0{let mut s=path.as_os_str().to_os_string();s.push("-shm");match state.sampler.lock(){Ok(mut sample)=>match BoundFile::new(&mut *sample,s.into()){Ok(b)=>Some(b),Err(e)=>return rc(e)},Err(_)=>return f::SQLITE_IOERR}}else{None};
 let parent=state.parent as *mut f::sqlite3_vfs;
 let result={let mut sample=match state.sampler.lock(){Ok(s)=>s,Err(_)=>return f::SQLITE_IOERR};match IoGate::global().run(&mut *sample,&bound,0,Mutation::Write{offset:0,length:if flags&f::SQLITE_OPEN_CREATE!=0{state.unit}else{0}},phase(),state.normal,state.recovery,state.unit,||{let code=(*parent).xOpen.unwrap()(parent,actual,p,flags,out);if code==f::SQLITE_OK{Ok(())}else{Err(code)}}){Ok(())=>f::SQLITE_OK,Err(Failure::Admission(e))=>rc(e),Err(Failure::Delegate(e))=>e}};if result!=f::SQLITE_OK{return result}
 let original=(*p).pMethods;if original.is_null(){return f::SQLITE_IOERR}
 if !(1..=3).contains(&(*original).iVersion)||(*original).xClose.is_none()||(*original).xFileSize.is_none()||(*original).xWrite.is_none()||(*original).xTruncate.is_none()||(*original).xDeviceCharacteristics.is_none(){if let Some(c)=(*original).xClose{c(p);}(*p).pMethods=std::ptr::null();return f::SQLITE_CANTOPEN}
 let mut ours=Box::new(std::ptr::read(original));ours.xClose=Some(close);ours.xWrite=Some(write);ours.xTruncate=Some(truncate);ours.xFileControl=Some(control);ours.xDeviceCharacteristics=Some(characteristics);
 #[cfg(test)] if ours.xSync.is_some(){ours.xSync=Some(sync)}
 if ours.iVersion>=2&&ours.xShmMap.is_some(){ours.xShmMap=Some(shm_map_dispatch)}
 if ours.iVersion>=3{ours.xFetch=Some(fetch);ours.xUnfetch=Some(unfetch)}
 files().lock().unwrap().insert(p as usize,Arc::new(File{original:original as usize,state,bound,actual_path:path,shm,_temporary_name:temporary}));(*p).pMethods=Box::into_raw(ours);f::SQLITE_OK
})}
unsafe extern "C" fn shm_map_dispatch(p:*mut f::sqlite3_file,r:c_int,n:c_int,e:c_int,o:*mut *mut c_void)->c_int{unsafe{shm(p,r,n,e,o)}}
/// Register once per candidate lifetime. Caller owns and protects temp directory;
/// callers must open ALL writer connections by this VFS name. Registry lives until
/// process exit because SQLite keeps raw pointers; never unregister live files.
/// Supplied Sampler must validate physical volume identity and reject reparse paths.
pub fn register(name:&str,temp:&Path,sampler:Box<dyn Sampler+Send>,normal_floor:u64,recovery_floor:u64,allocation_unit:u64)->Result<(),String>{unsafe{
 if normal_floor<64*1024*1024||recovery_floor>=normal_floor||!allocation_unit.is_power_of_two(){return Err("invalid floor/allocation unit".into())}
 let meta=std::fs::symlink_metadata(temp).map_err(|e|e.to_string())?;if !meta.is_dir()||meta.file_type().is_symlink(){return Err("owned TEMP must be an existing ordinary directory".into())}let temp=temp.canonicalize().map_err(|e|e.to_string())?;
 let parent=f::sqlite3_vfs_find(std::ptr::null());if parent.is_null(){return Err("no default VFS".into())}let native=CStr::from_ptr((*parent).zName).to_bytes();if native!=b"unix"&&native!=b"win32"{return Err("only audited native unix/win32 filename conventions supported".into())}
 if !(1..=3).contains(&(*parent).iVersion){return Err("unsupported VFS version".into())}let name=CString::new(name).map_err(|e|e.to_string())?;if !f::sqlite3_vfs_find(name.as_ptr()).is_null(){return Err("VFS name already registered".into())}
 let mut v=Box::new(std::ptr::read(parent));v.zName=name.into_raw();v.pNext=std::ptr::null_mut();v.xOpen=Some(open);let v=Box::into_raw(v);
 VFS.get_or_init(||Mutex::new(HashMap::new())).lock().map_err(|_|"VFS registry poisoned")?.insert(v as usize,Arc::new(State{parent:parent as usize,sampler:Mutex::new(DynSampler(sampler)),temp,normal:normal_floor,recovery:recovery_floor,unit:allocation_unit}));
 let code=f::sqlite3_vfs_register(v,0);if code!=f::SQLITE_OK{return Err(format!("VFS registration: {code}"))}Ok(())
}}
#[cfg(test)]mod tests{
 use super::*;
 struct Sample{free:Arc<AtomicU64>,paths:Arc<Mutex<Vec<PathBuf>>>}
 impl Sampler for Sample{fn bind(&mut self,p:&Path)->Result<Binding,Error>{let canonical=if p.exists(){p.canonicalize()}else{p.parent().unwrap().canonicalize().map(|a|a.join(p.file_name().unwrap()))}.map_err(|e|Error::Io(e.to_string()))?;self.paths.lock().unwrap().push(canonical.clone());Ok(Binding{volume:Volume("linux-runtime-fixture-policy-sample".into()),canonical})}fn available(&mut self,_:&Volume)->Result<u64,Error>{Ok(self.free.load(Ordering::SeqCst))}}
 #[test]fn native_delegated_vfs_wal_and_actual_null_temp_growth_guard(){unsafe{
 let dir=std::env::current_dir().unwrap().join(format!(".owned-adapter-{}",std::process::id()));std::fs::create_dir(&dir).unwrap();struct Cleanup{path:PathBuf,complete:bool}
 impl Cleanup{fn finish(&mut self){std::fs::remove_dir_all(&self.path).unwrap();self.complete=true;}}
 impl Drop for Cleanup{fn drop(&mut self){if !self.complete{use std::io::Write;let _=writeln!(std::io::stderr(),"COMPONENT_FIXTURE_RETAINED path={} panicking={}",self.path.display(),std::thread::panicking());}}}let mut cleanup=Cleanup{path:dir.clone(),complete:false};
 let canonical_dir=dir.canonicalize().unwrap();
 let free=Arc::new(AtomicU64::new(4*1024*1024*1024));let paths=Arc::new(Mutex::new(Vec::new()));let name="capacity-r5-adapter-test";
 register(name,&dir,Box::new(Sample{free:free.clone(),paths:paths.clone()}),64*1024*1024,4096,4096).unwrap();
 let db=rusqlite::Connection::open_with_flags_and_vfs(dir.join("main.sqlite"),rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE|rusqlite::OpenFlags::SQLITE_OPEN_CREATE,name).unwrap();
 db.execute_batch("PRAGMA journal_mode=WAL;PRAGMA synchronous=FULL;CREATE TABLE t(x);INSERT INTO t VALUES(1);PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
 assert!(paths.lock().unwrap().iter().any(|p|p.to_string_lossy().ends_with("-shm")));
 // Own the raw TEMP handle before xOpen, including failed assertions.
 struct OwnedTemp(*mut f::sqlite3_file);
 impl OwnedTemp{unsafe fn close(&mut self)->c_int{unsafe{
  let file=std::mem::replace(&mut self.0,std::ptr::null_mut());if file.is_null(){return f::SQLITE_OK}
  let methods=(*file).pMethods;
  let result=if methods.is_null(){f::SQLITE_OK}else{match (*methods).xClose{Some(close)=>close(file),None=>f::SQLITE_IOERR_CLOSE}};
  f::sqlite3_free(file.cast());result
 }}}
 impl Drop for OwnedTemp{fn drop(&mut self){let result=unsafe{self.close()};if result!=f::SQLITE_OK{use std::io::Write;let _=writeln!(std::io::stderr(),"COMPONENT_TEMP_CLOSE_ERROR code={result}");}}}
 let cname=CString::new(name).unwrap();let v=f::sqlite3_vfs_find(cname.as_ptr());assert!(!v.is_null());
 let file=f::sqlite3_malloc((*v).szOsFile) as *mut f::sqlite3_file;assert!(!file.is_null());(*file).pMethods=std::ptr::null();let mut owned_temp=OwnedTemp(file);let mut output=0;
 assert_eq!((*v).xOpen.unwrap()(v,std::ptr::null(),file,f::SQLITE_OPEN_READWRITE|f::SQLITE_OPEN_TEMP_DB,&mut output),f::SQLITE_OK);
 let meta=entry(file);assert!(meta.actual_path.starts_with(&canonical_dir));assert_eq!(meta.bound.path,canonical_dir);let buf=[0_u8;4096];let io=&*(*file).pMethods;
 assert_eq!(io.xWrite.unwrap()(file,buf.as_ptr().cast(),4096,0),f::SQLITE_OK);
 free.store(64*1024*1024,Ordering::SeqCst);
 let main_file={let map=files().lock().unwrap();*map.iter().find(|(_,m)|m.actual_path==dir.join("main.sqlite")).unwrap().0 as *mut f::sqlite3_file};
 let mut mapped=std::ptr::null_mut();assert_eq!((*(*main_file).pMethods).xShmMap.unwrap()(main_file,2,32768,1,&mut mapped),f::SQLITE_FULL);assert!(mapped.is_null());
 assert_eq!(io.xWrite.unwrap()(file,buf.as_ptr().cast(),4096,4096),f::SQLITE_FULL);
 assert_eq!(io.xTruncate.unwrap()(file,8192),f::SQLITE_FULL);
 assert_eq!(io.xTruncate.unwrap()(file,0),f::SQLITE_OK);
 let mut hint=1048576_i64;assert_eq!(io.xFileControl.unwrap()(file,f::SQLITE_FCNTL_SIZE_HINT,(&mut hint as *mut i64).cast()),f::SQLITE_NOTFOUND);
 assert_eq!(io.xFileControl.unwrap()(file,f::SQLITE_FCNTL_CHUNK_SIZE,(&mut hint as *mut i64).cast()),f::SQLITE_NOTFOUND);
 assert_eq!(io.xFileControl.unwrap()(file,f::SQLITE_FCNTL_BEGIN_ATOMIC_WRITE,std::ptr::null_mut()),f::SQLITE_NOTFOUND);
 free.store(4*1024*1024*1024,Ordering::SeqCst);assert_eq!(owned_temp.close(),f::SQLITE_OK);assert!(!meta.actual_path.exists());
 let catalog=dir.join("tag catalog.sqlite");let c=rusqlite::Connection::open(&catalog).unwrap();c.execute_batch("CREATE TABLE tags(name);INSERT INTO tags VALUES('tag')").unwrap();drop(c);
 let uri=format!("file:{}?mode=ro",catalog.to_str().unwrap().replace(' ',"%20"));db.execute("ATTACH DATABASE ?1 AS tags",[&uri]).unwrap();assert_eq!(db.query_row("SELECT count(*) FROM tags.tags",[],|r|r.get::<_,i64>(0)).unwrap(),1);assert!(db.execute("INSERT INTO tags.tags VALUES('denied')",[]).is_err());db.execute_batch("DETACH DATABASE tags").unwrap();
 let bad=format!("{uri}&immutable=1");assert!(db.execute("ATTACH DATABASE ?1 AS tags",[bad]).is_err());
 assert_eq!(db.query_row("SELECT count(*) FROM t",[],|r|r.get::<_,i64>(0)).unwrap(),1);drop(db);
 println!("ADAPTER native unix delegated WAL/SHM=true actual_NULL_TEMP_owned=true xWrite_xTruncate_xShmMap_floor_rejected=true shrinking_allowed=true size_hint_chunk_atomic=NOTFOUND temp_cleaned=true readonly_percent_encoded_catalog_URI=true unsupported_URI_rejected=true; free-space sample is injected policy fixture, not real disk exhaustion");
 cleanup.finish();
 }}
}
