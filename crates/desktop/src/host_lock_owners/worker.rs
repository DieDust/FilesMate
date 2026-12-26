//! Isolated read-only queries. Only this captured child is stopped on cancel/deadline.
use super::native::{Owner,Report};
use fm_contracts::{Cancel,LocatedFile};
use serde_json::{json,Value};
use std::{io::{Read,Write},process::{Command,Stdio},os::windows::process::CommandExt,time::{Duration,Instant},sync::mpsc};
const MAX_WIRE:usize=1024*1024;
use std::sync::atomic::{AtomicBool, Ordering};

static QUERY_BUSY: AtomicBool = AtomicBool::new(false);
struct Slot<'a>(&'a AtomicBool);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl<'a> Slot<'a> {
    // Dismissing and reopening a card can race with the previous child's
    // cancellation. Wait on the query worker, never the window thread. Do
    // not spawn another child until the old guard has actually released.
    fn acquire(busy: &'a AtomicBool, cancel: &Cancel, grace: Duration) -> Result<Option<Self>, String> {
        let until = Instant::now() + grace;
        while !cancel.is_cancelled() {
            if busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                return Ok(Some(Self(busy)));
            }
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("An owner query is still ending; retry after it stops".into());
            }
            std::thread::park_timeout(remaining.min(Duration::from_millis(10)));
        }
        Ok(None)
    }
}
fn encode(r:&Report)->Value{json!({"targets":r.targets,"scanned":r.scanned,"partial":r.partial,"cancelled":r.cancelled,"notices":r.notices,"coverage":{"volume":r.coverage.volume,"processes_seen":r.coverage.processes_seen,"processes_checked":r.coverage.processes_checked,"processes_restricted":r.coverage.processes_restricted,"processes_unavailable":r.coverage.processes_unavailable,"handles_seen":r.coverage.handles_seen,"handles_checked":r.coverage.handles_checked,"unresolved_handles":r.coverage.unresolved_handles,"truncated":r.coverage.truncated,"references_limited":r.coverage.references_limited},"owners":r.owners})}
fn decode(v:Value)->Result<Report,String>{
 let result=v["owners"].as_array().ok_or("Invalid query owners")?;
 if result.len()>256{return Err("Owner result limit exceeded".into())}
 let owners:Vec<Owner>=serde_json::from_value(v["owners"].clone()).map_err(|e|e.to_string())?;
 let notices:Vec<String>=serde_json::from_value(v["notices"].clone()).map_err(|e|e.to_string())?;
 let valid_path=|p:&str|p.len()<=32768&&!p.contains('\0');
 let limit=super::volume236_model::MAX_REFERENCES_PER_OWNER;
 if notices.len()>8||notices.iter().any(|s|s.len()>2048)||owners.iter().any(|owner|
  !valid_path(&owner.image)||owner.files.len()>limit||owner.references.len()>limit||owner.modules.len()>limit
   ||owner.references.iter().chain(&owner.modules).any(|path|!valid_path(path))) {
  return Err("Owner response budget exceeded".into());
 }
 let targets:Vec<LocatedFile>=serde_json::from_value(v["targets"].clone()).map_err(|e|e.to_string())?;if targets.len()>64{return Err("Invalid target count".into())}
 let cv=&v["coverage"];let number=|key:&str,max:u64|cv[key].as_u64().filter(|n|*n<=max).map(|n|n as usize).ok_or("Invalid coverage count");
 let coverage=super::volume236_model::Coverage{volume:cv["volume"].as_bool().ok_or("Invalid query scope")?,processes_seen:number("processes_seen",4096)?,processes_checked:number("processes_checked",4096)?,processes_restricted:number("processes_restricted",4096)?,processes_unavailable:number("processes_unavailable",4096)?,handles_seen:number("handles_seen",1_000_000)?,handles_checked:number("handles_checked",250_000)?,unresolved_handles:number("unresolved_handles",1_000_000)?,references_limited:cv["references_limited"].as_bool().ok_or("Invalid reference bound")?,truncated:cv["truncated"].as_bool().ok_or("Invalid coverage bound")?};
 Ok(Report{coverage,owners,targets,scanned:v["scanned"].as_u64().filter(|n|*n<=250_064).ok_or("Invalid scanned count")?as usize,partial:v["partial"].as_bool().ok_or("Invalid partial")?,cancelled:v["cancelled"].as_bool().ok_or("Invalid cancelled")?,notices})
}
pub fn entry()->i32{
 let result=(||->Result<Value,String>{let mut bytes=vec![];std::io::stdin().take(65537).read_to_end(&mut bytes).map_err(|e|e.to_string())?;if bytes.len()>65536{return Err("Owner request budget exceeded".into())}let request:Value=serde_json::from_slice(&bytes).map_err(|e|e.to_string())?;if let Some(path)=request["drive"].as_str(){let root=super::native::capture_drive(std::path::Path::new(path))?;super::volume236_native::query(&root,&Cancel::default()).map(|r|encode(&r))}else{let files:Vec<LocatedFile>=serde_json::from_value(request["files"].clone()).map_err(|e|e.to_string())?;super::native::query(&files,&Cancel::default()).map(|r|encode(&r))}})();
 let response=match result{Ok(r)=>json!({"ok":r}),Err(e)=>json!({"error":e})};let bytes=serde_json::to_vec(&response).unwrap();if bytes.len()>MAX_WIRE{return 2}if std::io::stdout().write_all(&bytes).is_err(){return 3}0
}
pub fn query(files:&[LocatedFile],cancel:&Cancel)->Result<Report,String>{
 if files.is_empty()||files.len()>64{return Err("Owner query requires 1-64 captured items".into())}for file in files{super::path_policy::normalize(&file.path)?;}
 request(json!({"files":files}),cancel)
}
pub fn query_drive(path:&std::path::Path,cancel:&Cancel)->Result<Report,String>{
 let(path,root)=super::path_policy::normalize(path)?;if !root{return Err("Expected an explicit local drive root".into())}request(json!({"drive":path}),cancel)
}
fn request(value:Value,cancel:&Cancel)->Result<Report,String>{
 let Some(_slot) = Slot::acquire(&QUERY_BUSY, cancel, Duration::from_millis(550))? else {
     return Ok(Report { partial: true, cancelled: true, ..Default::default() });
 };
 let bytes=serde_json::to_vec(&value).map_err(|e|e.to_string())?;if bytes.len()>65536{return Err("Owner request budget exceeded".into())}
 if cancel.is_cancelled(){return Ok(Report{partial:true,cancelled:true,..Default::default()})}
 let mut child=Command::new(std::env::current_exe().map_err(|e|e.to_string())?).arg("--lock-owner-worker").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(0x08000000).spawn().map_err(|e|e.to_string())?;
 // Existing platform guard: own-child-only kill-on-close and 384MiB process cap.
 let _lifetime=match fm_platform_windows::process_lifetime::Lifetime::bind(&child){Ok(v)=>v,Err(e)=>{let _=child.kill();return Err(format!("Owner worker isolation unavailable: {e}"))}};
 let mut input=child.stdin.take().unwrap();let writer=std::thread::spawn(move||{let result=input.write_all(&bytes);drop(input);result});
 let mut output=child.stdout.take().unwrap();let(tx,rx)=mpsc::sync_channel(1);let reader=std::thread::spawn(move||{let mut data=vec![];let result=output.by_ref().take((MAX_WIRE+1)as u64).read_to_end(&mut data);let _=tx.send(result.map(|_|data));});
 let end=Instant::now()+Duration::from_secs(6);let mut stopped=None;
 let status=loop{
  if cancel.is_cancelled(){stopped=Some("cancelled".into());break None}
  match child.try_wait(){Ok(Some(s))=>break Some(s),Ok(None)=>{},Err(e)=>{stopped=Some(e.to_string());break None}}
  if cancel.is_cancelled(){stopped=Some("cancelled".into());break None}if Instant::now()>=end{stopped=Some("Owner query timed out; results are incomplete".into());break None}std::thread::park_timeout(Duration::from_millis(15));
 };
 if let Some(reason)=stopped{
  // This handle belongs to our just-spawned query child, never an occupying PID.
  let _=child.kill();let end=Instant::now()+Duration::from_millis(500);while child.try_wait().ok().flatten().is_none()&&Instant::now()<end{std::thread::park_timeout(Duration::from_millis(10));}
  if writer.is_finished(){let _=writer.join();}if reader.is_finished(){let _=reader.join();}
  if child.try_wait().ok().flatten().is_none(){
   // Retain the sole query slot until this exact owned child exits. A hung OS
   // call must not let repeated cancel/refresh grow an unbounded worker fleet.
   std::mem::forget(_slot);
   let _=std::thread::Builder::new().name("fm-owner-cleanup".into()).spawn(move||{if child.wait().is_ok(){QUERY_BUSY.store(false,std::sync::atomic::Ordering::Release);}});
  }
  return if reason=="cancelled"{Ok(Report{partial:true,cancelled:true,notices:vec!["查询已取消，结果不完整".into()],..Default::default()})}else{Err(reason)}
 }
 if !status.is_some_and(|s|s.success()){return Err(format!("Owner query worker exited: {:?}",status.and_then(|s|s.code())))}
 let bytes=rx.recv_timeout(Duration::from_millis(500)).map_err(|_|"Owner response deadline")?.map_err(|e|e.to_string())?;if bytes.len()>MAX_WIRE{return Err("Owner response exceeded budget".into())}
 let _=reader.join();let _=writer.join();if cancel.is_cancelled(){return Ok(Report{partial:true,cancelled:true,..Default::default()})}let value:Value=serde_json::from_slice(&bytes).map_err(|e|e.to_string())?;if let Some(error)=value["error"].as_str(){return Err(error.into())}decode(value["ok"].clone())
}

#[cfg(test)]
mod slot_tests {
    use super::*;

    #[test]
    fn reopening_waits_for_exact_owner_instead_of_starting_a_second_worker() {
        let busy = AtomicBool::new(false);
        let stop = Cancel::default();
        let first = Slot::acquire(&busy, &stop, Duration::ZERO).unwrap().unwrap();
        assert!(Slot::acquire(&busy, &stop, Duration::ZERO).is_err());
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(25));
                drop(first);
            });
            let next = Slot::acquire(&busy, &stop, Duration::from_secs(1)).unwrap().unwrap();
            assert!(busy.load(Ordering::Acquire));
            drop(next);
        });
        assert!(!busy.load(Ordering::Acquire));
    }

    #[test]
    fn cancelled_waiter_does_not_release_another_query_or_claim_a_free_slot() {
        let busy = AtomicBool::new(true);
        let stop = Cancel::default();
        stop.cancel();
        assert!(Slot::acquire(&busy, &stop, Duration::ZERO).unwrap().is_none());
        assert!(busy.load(Ordering::Acquire));
        busy.store(false, Ordering::Release);
        assert!(Slot::acquire(&busy, &stop, Duration::ZERO).unwrap().is_none());
        assert!(!busy.load(Ordering::Acquire));
    }
}
