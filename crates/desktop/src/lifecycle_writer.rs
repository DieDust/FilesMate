//! Latest-value, owned lifecycle status writer. Never performs filesystem I/O on the UI thread.
use std::{path::{Path,PathBuf},sync::{Arc,Condvar,Mutex},thread::{self,JoinHandle},time::Duration};
#[derive(Default)]
struct Pending { value:Option<String>, stop:bool }
pub(super) struct Writer { pending:Arc<(Mutex<Pending>,Condvar)>, thread:Option<JoinHandle<()>> }
impl Writer {
 pub fn start(path:PathBuf)->std::io::Result<Self> {
  let pending=Arc::new((Mutex::new(Pending::default()),Condvar::new()));let worker=pending.clone();
  let handle=thread::Builder::new().name("fm-lifecycle".into()).spawn(move||loop {
   let (lock,wake)=&*worker;let mut slot=lock.lock().unwrap_or_else(|e|e.into_inner());
   while slot.value.is_none()&&!slot.stop {slot=wake.wait(slot).unwrap_or_else(|e|e.into_inner());}
   let Some(value)=slot.value.take() else {break};drop(slot);
   if let Err(error)=persist(&path,&value) { diagnostic("lifecycle_write_failed",0,Some(error.to_string())); }
  })?;
  Ok(Self{pending,thread:Some(handle)})
 }
 pub fn submit(&self,value:String) {
  let (lock,wake)=&*self.pending;let mut slot=lock.lock().unwrap_or_else(|e|e.into_inner());
  slot.value=Some(value);wake.notify_one();
 }
 pub fn finish(&mut self) {
  {let (lock,wake)=&*self.pending;let mut slot=lock.lock().unwrap_or_else(|e|e.into_inner());slot.stop=true;wake.notify_one();}
  if let Some(handle)=self.thread.take(){let _=handle.join();}
 }
}
fn persist(path:&Path,value:&str)->std::io::Result<()> {
 let temporary=path.with_extension("json.tmp");std::fs::write(&temporary,value)?;
 // An external reader/AV may briefly omit FILE_SHARE_DELETE. Keep the old valid
 // snapshot and retry the same owned temporary file; never truncate the target.
 let delays=[5,15,40,100,200];
 for attempt in 0..=delays.len() {
  #[cfg(not(test))] let result=fm_platform_windows::replace_owned_file(&temporary,path);
  #[cfg(test)] let result=std::fs::rename(&temporary,path);
  match result {
   Ok(())=>{if attempt>0{diagnostic("lifecycle_write_recovered",attempt,None);}return Ok(())},
   Err(error) if attempt==delays.len()=>return Err(error),
   Err(_)=>thread::sleep(Duration::from_millis(delays[attempt])),
  }
 }
 unreachable!()
}
fn diagnostic(event:&str,retries:usize,error:Option<String>) {
 #[cfg(not(test))] crate::record(serde_json::json!({"event":event,"retries":retries,"error":error}));
 #[cfg(test)] eprintln!("{event}: {retries} {error:?}");
}
#[cfg(test)]
mod tests {
 use super::*;
 fn target(name:&str)->PathBuf {std::env::temp_dir().join(format!("fm-lifecycle-{}-{name}.json",std::process::id()))}
 #[test] fn flushes_latest_terminal_snapshot() {
  let p=target("terminal");let mut w=Writer::start(p.clone()).unwrap();
  for i in 0..500{w.submit(i.to_string());}w.submit("exited".into());w.finish();
  assert_eq!(std::fs::read_to_string(p).unwrap(),"exited");
 }
 #[test] fn permanent_failure_keeps_prior_snapshot() {
  let p=target("directory");std::fs::create_dir_all(&p).unwrap();
  assert!(persist(&p,"new").is_err());assert!(p.is_dir());
 }
 #[cfg(windows)]
 #[test] fn transient_reader_without_delete_share_recovers_atomically() {
  use std::os::windows::fs::OpenOptionsExt;
  let p=target("sharing");std::fs::write(&p,"old").unwrap();
  let file=std::fs::OpenOptions::new().read(true).share_mode(1).open(&p).unwrap();
  let reader=thread::spawn(move||{thread::sleep(Duration::from_millis(35));drop(file);});
  let mut w=Writer::start(p.clone()).unwrap();w.submit("new".into());w.finish();reader.join().unwrap();
  assert_eq!(std::fs::read_to_string(p).unwrap(),"new");
 }
}
