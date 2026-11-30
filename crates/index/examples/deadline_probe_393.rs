//! Bounded real-worker observer. Only test transport timing is altered.
//! The broker and Controller are mechanically compiled from unchanged sources.
pub use fm_index::*;
pub type IndexAction = management::Action;
pub type IndexReply = management::Reply;
pub type IndexStatus = management::Status;
#[path="../../application/src/index_management_flow.rs"]
mod real_controller;
use std::{any::Any, io::{Read, Write}, path::PathBuf, sync::{Arc, Condvar, Mutex, OnceLock, mpsc}, time::{Duration, Instant}};
use fm_contracts::*;
use fm_directory::service::Command as DirectoryCommand;
// Exact private production constant; no tag catalog authority is provided.
mod tag_projection { pub(crate) const ENV: &str = "FM_TAG_DATA_ROOT"; }
use fm_index::ipc::{Response, Request};
use serde_json::{Value, json};
struct Observation {
    start: Instant,
    mode: String,
    released: Mutex<bool>,
    wake: Condvar,
    events: Mutex<Vec<Value>>,
}
static O: OnceLock<Observation> = OnceLock::new();
fn event(kind: &str, value: Value) {
    let o=O.get().unwrap();
    let row=json!({"event":kind,"seconds":o.start.elapsed().as_secs_f64(),"value":value});
    let mut rows=o.events.lock().unwrap();
    let mut stdout=std::io::stdout().lock();
    writeln!(stdout,"{row}").unwrap();stdout.flush().unwrap();rows.push(row);
}
fn release() {
    let o=O.get().unwrap();*o.released.lock().unwrap()=true;o.wake.notify_all();
}
fn gate() -> Result<(),String> {
    let o=O.get().unwrap();
    let (released,wait)=o.wake.wait_timeout_while(o.released.lock().unwrap(),Duration::from_secs(25),|v| !*v).unwrap();
    if wait.timed_out() && !*released {return Err("393 bounded observer gate was not released".into());}
    Ok(())
}
mod observed_ipc {
    use super::*;
    use std::collections::HashMap;
    use fm_index::ipc::{WirePath, PROTOCOL_MAJOR, PROTOCOL_MINOR, QUEUE, encode, event_ticket, event_request};
    fn read_frame<T: serde::de::DeserializeOwned+'static>(reader: &mut impl Read) -> Result<Option<T>,String> {
        let value=fm_index::ipc::read_frame::<T>(reader)?;
        if let Some(response)=value.as_ref().and_then(|v|(v as &dyn Any).downcast_ref::<Response>()) {
            event("wire_decoded",serde_json::to_value(response).unwrap());
            let mode=&O.get().unwrap().mode;
            let held=match response {
                Response::Hello{..} => matches!(mode.as_str(),"hello-expiry"|"opening-close"|"opening-abort"),
                Response::Management(reply) => mode=="status-expiry" && reply.request==39301,
                _ => false,
            };
            if held {event("gate_enter",serde_json::to_value(response).unwrap());gate()?;event("gate_release",serde_json::to_value(response).unwrap());}
        }
        Ok(value)
    }
    fn write_frame<T: serde::Serialize>(writer: &mut impl Write, value: &T)->Result<(),String> {
        let result=fm_index::ipc::write_frame(writer,value);
        if result.is_ok() {
            let value=serde_json::to_value(value).unwrap();
            event("wire_written",value.clone());
            if value==json!("Shutdown") {release();}
        }
        result
    }
    #[path="C:/FilesMate-QA/development/user-visible-repair-20261105/tab-crash-owned-observation-346-01/workspace/crates/index/src/ipc/broker.rs"]
    pub mod broker;
}
enum Broker { Original(fm_index::ipc::broker::Client), Observed(observed_ipc::broker::Client) }
impl Broker {
    fn send(&self,id:u64,tx:mpsc::SyncSender<IndexReply>)->Result<(),String> {
        let command=Command::Manage{request:id,action:IndexAction::Inspect,reply:tx};
        match self {Self::Original(c)=>c.send(command),Self::Observed(c)=>c.send(command)}
    }
    fn state(&self)->(u32,bool) {
        match self {Self::Original(c)=>{let m=c.metrics();(m.pid,m.opening)},Self::Observed(c)=>{let m=c.metrics();(m.pid,m.opening)}}
    }
    fn shutdown(&self) {match self {Self::Original(c)=>c.shutdown(),Self::Observed(c)=>c.shutdown()}}
    fn abort(&self) {match self {Self::Original(c)=>c.abort_background().unwrap(),Self::Observed(c)=>c.abort_background().unwrap()}}
}
fn until(end:Instant, predicate:impl Fn()->bool) {
    while !predicate() {assert!(Instant::now()<end,"393 observation condition not reached");std::thread::park_timeout(Duration::from_millis(5));}
}
fn terminal(rx:&mpsc::Receiver<IndexReply>,c:&mut real_controller::Controller,client:&Broker)->IndexReply {
    // Capture slack is NOT permission to accept a late successful business result.
    let reply=rx.recv_timeout(Duration::from_secs(12)).expect("393 finite capture did not obtain the actual terminal");
    assert!(c.receive(&reply).is_some(),"actual current Controller request binding");
    event("terminal",json!({"reply":reply,"phase":format!("{:?}",c.read_phase),"pending":c.pending.len(),"pid":client.state().0,"opening":client.state().1}));
    reply
}
fn main() {
    let args:Vec<_>=std::env::args_os().skip(1).collect();assert_eq!(args.len(),3);
    let mode=args[0].to_str().unwrap().to_string();
    assert!(matches!(mode.as_str(),"cold-capture"|"normal"|"hello-expiry"|"status-expiry"|"opening-close"|"opening-abort"));
    let cache=PathBuf::from(&args[1]);let worker=PathBuf::from(&args[2]);
    assert!(cache.is_absolute() && worker.is_absolute());
    assert_eq!(std::fs::read(cache.join("393-owned.marker")).unwrap(),b"FilesMate393 owned no-volume Store\n");
    std::fs::OpenOptions::new().create_new(true).write(true).open(cache.join("393-consumed.marker")).unwrap();
    let captured=serde_json::to_value(read_scope::ReadScope::private(vec![cache.clone()]).unwrap().binding()).unwrap();
    let binding=serde_json::from_value(json!({"InspectStore":{"version":1,"cache":captured["Private"]["roots"][0]}})).unwrap();
    let scope=read_scope::ReadScope::from_binding(binding).unwrap();
    assert!(scope.inspect_only() && !scope.volume_allowed());
    assert!(O.set(Observation{start:Instant::now(),mode:mode.clone(),released:Mutex::new(false),wake:Condvar::new(),events:Mutex::new(vec![])}).is_ok());
    let client=if mode=="cold-capture" {Broker::Original(fm_index::ipc::broker::Client::start_with_read_scope(cache,worker,None,scope).unwrap())}
        else {Broker::Observed(observed_ipc::broker::Client::start_with_read_scope(cache,worker,None,scope).unwrap())};
    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let (tx,rx)=mpsc::sync_channel(1);let mut c=real_controller::Controller::default();
        let submitted=Instant::now();event("submit",json!({"id":39301,"business_budget_seconds":10,"capture_budget_seconds":12}));
        c.send(39301,IndexAction::Inspect,false,|id,_|client.send(id,tx)).unwrap();
        if matches!(mode.as_str(),"opening-close"|"opening-abort") {
            until(submitted+Duration::from_secs(7),||O.get().unwrap().events.lock().unwrap().iter().any(|r|r["event"]=="gate_enter"));
            until(submitted+Duration::from_secs(7),||submitted.elapsed()>=Duration::from_millis(5250));
            assert_eq!(client.state(),(0,true));event("opening_stop",json!({"kind":mode,"pid":0,"opening":true}));
            if mode=="opening-close" {client.shutdown();}else {client.abort();release();}
            let reply=terminal(&rx,&mut c,&client);assert!(reply.result.is_err());assert_eq!(c.read_phase,real_controller::ReadPhase::Failed);
            until(Instant::now()+Duration::from_secs(4),||client.state()==(0,false));
        } else {
            let reply=terminal(&rx,&mut c,&client);let elapsed=submitted.elapsed();
            if matches!(mode.as_str(),"hello-expiry"|"status-expiry") {
                assert!(reply.result.as_ref().is_err_and(|e|e.contains("\u{8d85}\u{65f6}")),"exact expiry terminal required");
                assert!(elapsed>=Duration::from_secs(10) && elapsed<Duration::from_secs(12));
                assert_eq!(c.read_phase,real_controller::ReadPhase::Failed);assert!(!c.can_write());
                if mode=="hello-expiry" {assert_eq!(client.state(),(0,true));}else {assert!(client.state().0>0);}
                event("expired_before_release",json!({"phase":"Failed","old_request":39301}));release();
                // FIFO pipe ordering plus the independent new reply proves the old
                // real Status was processed without delivering a duplicate terminal.
                until(Instant::now()+Duration::from_secs(4),||client.state().0>0);
                let (next_tx,next_rx)=mpsc::sync_channel(1);
                event("explicit_recovery_submit",json!({"id":39302,"phase_before":"Failed"}));
                c.send(39302,IndexAction::Inspect,false,|id,_|client.send(id,next_tx)).unwrap();
                let next=terminal(&next_rx,&mut c,&client);assert!(next.result.is_ok());
                assert_eq!(c.read_phase,real_controller::ReadPhase::Ready);
                assert!(rx.try_recv().is_err(),"late actual reply must not deliver a second old terminal");
                assert!(!c.drain(39303,|_,_|panic!("no implicit mutation replay")).unwrap());
            } else if reply.result.is_ok() {
                assert!(elapsed<Duration::from_secs(10),"capture slack cannot legalize late Ready");
                assert_eq!(c.read_phase,real_controller::ReadPhase::Ready);
            } else {
                assert_eq!(mode,"cold-capture");assert_eq!(c.read_phase,real_controller::ReadPhase::Failed);
                // Passive observation only, no second Inspect for this lawful cold case.
                until(submitted+Duration::from_secs(28),||client.state().0>0 || !client.state().1);
                event("cold_passive_result",json!({"pid":client.state().0,"opening":client.state().1,"submissions":1}));
            }
        }
        assert!(c.pending.is_empty());
        std::thread::park_timeout(Duration::from_millis(250));
        event("business_checks_passed",json!({"mode":mode,"phase":format!("{:?}",c.read_phase)}));
    }));
    release();client.shutdown();
    until(Instant::now()+Duration::from_secs(4),||client.state()==(0,false));
    std::thread::park_timeout(Duration::from_millis(100));
    event("closed",json!({"pid":client.state().0,"opening":client.state().1,"business_panicked":result.is_err()}));
    if let Err(error)=result {std::panic::resume_unwind(error);}
}
