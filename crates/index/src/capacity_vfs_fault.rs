//! Test-only, one-shot native VFS faults. No hook exists in non-test builds.
//! This is fault injection, not proof of physical disk failure or power-loss safety.
use crate::guarded_sql::IoPhase;
use rusqlite::ffi as f;
use std::{path::{Path,PathBuf},sync::{Arc,Mutex,OnceLock,atomic::{AtomicU64,Ordering}}};

#[derive(Clone,Copy,Debug,PartialEq,Eq,serde::Serialize)]
pub enum Point { WriteBefore, SyncBefore, SyncAfter }
#[derive(Clone,Debug)]
pub struct FaultSpec {
    /// Existing explicit owned child of FM_PRIVATE_READ_TEST_ROOT.
    pub owned_root:PathBuf,
    /// One exact main/WAL/SHM/journal file, not a suffix/prefix matcher.
    pub target:PathBuf,
    pub point:Point,
    pub phase:IoPhase,
    /// One-based count of matching native delegate opportunities.
    pub nth:u64,
}
#[derive(Clone,Debug,serde::Serialize)]
pub struct Receipt {
    pub target:PathBuf,
    pub point:Point,
    pub phase:String,
    pub nth:u64,
    pub matching_calls:u64,
    pub selected_calls:u64,
    pub injected_errors:u64,
    pub delegate_called:bool,
    pub delegate_result:Option<i32>,
    pub returned_code:Option<i32>,
    pub actual_path:Option<PathBuf>,
}
struct Active {id:u64,spec:FaultSpec,receipt:Arc<Mutex<Receipt>>,selected:bool}
static ACTIVE:OnceLock<Mutex<Option<Active>>>=OnceLock::new();
static NEXT:AtomicU64=AtomicU64::new(1);
fn active()->&'static Mutex<Option<Active>>{ACTIVE.get_or_init(||Mutex::new(None))}
pub struct FaultGuard {
    id:u64,
    receipt:Arc<Mutex<Receipt>>,
    // Pin the actual owned directory/name chain until injection is disarmed.
    #[cfg(windows)] _scope:crate::read_scope::ReadScope,
    #[cfg(windows)] _lease:crate::read_scope::ReadLease,
}
impl FaultGuard {
    pub fn receipt(&self)->Receipt {self.receipt.lock().unwrap_or_else(|e|e.into_inner()).clone()}
}
impl Drop for FaultGuard {
    fn drop(&mut self){
        let mut state=active().lock().unwrap_or_else(|e|e.into_inner());
        if state.as_ref().is_some_and(|a|a.id==self.id){*state=None;}
    }
}
fn ordinary(path:&Path,directory:bool)->Result<(),String>{
    let m=std::fs::symlink_metadata(path).map_err(|e|e.to_string())?;
    if m.file_type().is_symlink() || directory!=m.is_dir() || (!directory&&!m.is_file()){
        return Err("fault target/root must be ordinary".into());
    }
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes()&0x400!=0{return Err("fault fixture rejects reparse paths".into());}
    }
    Ok(())
}
fn canonical_target(path:&Path)->Result<PathBuf,String>{
    match std::fs::symlink_metadata(path){
        Ok(_)=>{ordinary(path,false)?;path.canonicalize().map_err(|e|e.to_string())},
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{
            let parent=path.parent().ok_or("fault target parent missing")?;
            ordinary(parent,true)?;
            Ok(parent.canonicalize().map_err(|e|e.to_string())?.join(path.file_name().ok_or("fault target name missing")?))
        },
        Err(e)=>Err(e.to_string()),
    }
}
pub fn arm(mut spec:FaultSpec)->Result<FaultGuard,String>{
    if spec.nth==0||spec.nth>1_000_000{return Err("fault occurrence must be bounded and one-based".into());}
    if !spec.owned_root.is_absolute()||!spec.target.is_absolute(){return Err("absolute owned fault paths required".into());}
    let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").ok_or("owned fixture environment missing")?);
    ordinary(&base,true)?;ordinary(&spec.owned_root,true)?;
    let base=base.canonicalize().map_err(|e|e.to_string())?;
    let root=spec.owned_root.canonicalize().map_err(|e|e.to_string())?;
    if root==base||!root.starts_with(&base){return Err("fault root must be a child of the explicit owned test root".into());}
    let target=canonical_target(&spec.target)?;
    if target.parent()!=Some(root.as_path()){return Err("fault target must be a direct child of its owned root".into());}
    let name=target.file_name().and_then(|s|s.to_str()).ok_or("fault target name must be Unicode")?;
    if !["compact-r6.sqlite","compact-r6.sqlite-wal","compact-r6.sqlite-shm","compact-r6.sqlite-journal"].contains(&name){
        return Err("unrecognized compact fault leaf".into());
    }
    #[cfg(windows)]
    let (scope,lease)={
        let scope=crate::read_scope::ReadScope::private(vec![spec.owned_root.clone()])?;
        let lease=scope.authorize(&spec.owned_root)?;
        (scope,lease)
    };
    #[cfg(not(windows))]
    return Err("owned VFS fault arming requires Windows".into());
    #[cfg(windows)] {
        spec.target=target;
        let id=NEXT.fetch_add(1,Ordering::SeqCst);
        if id==u64::MAX{return Err("fault identity exhausted".into());}
        let receipt=Arc::new(Mutex::new(Receipt{target:spec.target.clone(),point:spec.point,phase:format!("{:?}",spec.phase),nth:spec.nth,
            matching_calls:0,selected_calls:0,injected_errors:0,delegate_called:false,delegate_result:None,returned_code:None,actual_path:None}));
        let mut state=active().lock().unwrap_or_else(|e|e.into_inner());
        if state.is_some(){return Err("only one owned VFS fault may be armed per process".into());}
        *state=Some(Active{id,spec,receipt:receipt.clone(),selected:false});
        Ok(FaultGuard{id,receipt,_scope:scope,_lease:lease})
    }
}
#[derive(Clone,Copy)]
enum Operation {Write,Sync}
fn select(path:&Path,operation:Operation,phase:IoPhase)->Option<(Point,Arc<Mutex<Receipt>>)>{
    // This function never calls the native delegate while holding either mutex.
    let mut state=active().lock().unwrap_or_else(|e|e.into_inner());
    let a=state.as_mut()?;
    let matches=matches!((operation,a.spec.point),(Operation::Write,Point::WriteBefore)|(Operation::Sync,Point::SyncBefore|Point::SyncAfter));
    if !matches||phase!=a.spec.phase{return None;}
    let actual=canonical_target(path).ok()?;
    if actual!=a.spec.target{return None;}
    let mut receipt=a.receipt.lock().unwrap_or_else(|e|e.into_inner());
    receipt.matching_calls=receipt.matching_calls.saturating_add(1);
    if a.selected||receipt.matching_calls!=a.spec.nth{return None;}
    a.selected=true;receipt.selected_calls=1;receipt.actual_path=Some(actual);
    Some((a.spec.point,a.receipt.clone()))
}
fn run(path:&Path,operation:Operation,phase:IoPhase,delegate:impl FnOnce()->i32)->i32{
    let selected=select(path,operation,phase);
    let Some((point,receipt))=selected else{return delegate();};
    let code=match point {
        Point::WriteBefore=>f::SQLITE_IOERR_WRITE,
        Point::SyncBefore|Point::SyncAfter=>f::SQLITE_IOERR_FSYNC,
    };
    if point==Point::SyncAfter{
        let native=delegate();
        let mut r=receipt.lock().unwrap_or_else(|e|e.into_inner());
        r.delegate_called=true;r.delegate_result=Some(native);
        if native!=f::SQLITE_OK{r.returned_code=Some(native);return native;}
        r.injected_errors=1;r.returned_code=Some(code);
        code
    } else {
        let mut r=receipt.lock().unwrap_or_else(|e|e.into_inner());
        r.injected_errors=1;r.returned_code=Some(code);
        code
    }
}
pub(super) fn write(path:&Path,phase:IoPhase,delegate:impl FnOnce()->i32)->i32{run(path,Operation::Write,phase,delegate)}
pub(super) fn sync(path:&Path,phase:IoPhase,delegate:impl FnOnce()->i32)->i32{run(path,Operation::Sync,phase,delegate)}

#[cfg(windows)]
mod tests {
    use super::*;
    fn fixture()->(PathBuf,PathBuf){
        let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root required"));
        let root=base.join(format!("vfs-fault-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();let target=root.join("compact-r6.sqlite-wal");
        std::fs::write(&target,b"owned fault selector only").unwrap();(root,target)
    }
    fn spec(root:PathBuf,target:PathBuf,point:Point,nth:u64)->FaultSpec{FaultSpec{owned_root:root,target,point,phase:IoPhase::Commit,nth}}
    #[test]
    fn exact_path_phase_and_nth_are_one_shot_and_drop_disarms(){
        let(root,target)=fixture();let guard=arm(spec(root.clone(),target.clone(),Point::WriteBefore,2)).unwrap();
        let other=root.join("compact-r6.sqlite");std::fs::write(&other,b"other").unwrap();
        assert_eq!(write(&other,IoPhase::Commit,||17),17);
        assert_eq!(write(&target,IoPhase::Rollback,||18),18);
        assert_eq!(write(&target,IoPhase::Commit,||f::SQLITE_OK),f::SQLITE_OK);
        assert_eq!(write(&target,IoPhase::Commit,||panic!("delegate must not run")),f::SQLITE_IOERR_WRITE);
        assert_eq!(write(&target,IoPhase::Commit,||19),19);
        let r=guard.receipt();assert_eq!(r.matching_calls,3);assert_eq!(r.selected_calls,1);assert_eq!(r.injected_errors,1);assert!(!r.delegate_called);
        drop(guard);assert_eq!(write(&target,IoPhase::Commit,||20),20);
    }
    #[test]
    fn sync_after_requires_successful_delegate_and_records_native_result(){
        let(root,target)=fixture();let guard=arm(spec(root.clone(),target.clone(),Point::SyncAfter,1)).unwrap();
        assert_eq!(sync(&target,IoPhase::Commit,||f::SQLITE_OK),f::SQLITE_IOERR_FSYNC);
        let r=guard.receipt();assert!(r.delegate_called);assert_eq!(r.delegate_result,Some(f::SQLITE_OK));assert_eq!(r.injected_errors,1);
        drop(guard);
        let guard=arm(spec(root,target.clone(),Point::SyncAfter,1)).unwrap();
        assert_eq!(sync(&target,IoPhase::Commit,||f::SQLITE_BUSY),f::SQLITE_BUSY);
        let r=guard.receipt();assert!(r.delegate_called);assert_eq!(r.selected_calls,1);assert_eq!(r.injected_errors,0);assert_eq!(r.returned_code,Some(f::SQLITE_BUSY));
    }
    #[test]
    fn arming_rejects_unknown_leaf_outside_root_and_nested_arm(){
        let(root,target)=fixture();
        assert!(arm(spec(root.clone(),root.join("unrelated"),Point::SyncBefore,1)).is_err());
        assert!(arm(spec(root.clone(),root.parent().unwrap().join("compact-r6.sqlite"),Point::SyncBefore,1)).is_err());
        assert!(arm(spec(root.clone(),target.clone(),Point::SyncBefore,0)).is_err());
        let guard=arm(spec(root.clone(),target.clone(),Point::SyncBefore,1)).unwrap();
        assert!(arm(spec(root,target.clone(),Point::SyncBefore,1)).is_err());
        assert_eq!(sync(&target,IoPhase::Commit,||panic!("delegate must not run")),f::SQLITE_IOERR_FSYNC);
        assert_eq!(guard.receipt().injected_errors,1);
    }
}
