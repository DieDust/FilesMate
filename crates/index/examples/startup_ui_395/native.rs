//! Real worker transport observer. Only delivery of genuine decoded Hello is gated.
use fm_index::*;
use fm_contracts::*;
use fm_index::ipc::{Response,Request};
use std::{any::Any,io::{Read,Write},path::PathBuf,sync::{mpsc,Arc,Mutex,OnceLock,atomic::{AtomicBool,Ordering}},time::{Instant,Duration}};
use fm_directory::service::Command as DirectoryCommand;
struct Observer{start:Instant,released:AtomicBool,events:Mutex<Vec<serde_json::Value>>}
static OBS:OnceLock<Observer>=OnceLock::new();
pub fn init(){assert!(OBS.set(Observer{start:Instant::now(),released:AtomicBool::new(false),events:Mutex::new(vec![])}).is_ok());}
pub fn event(kind:&str,value:serde_json::Value){if let Some(o)=OBS.get(){let v=serde_json::json!({"event":kind,"seconds":o.start.elapsed().as_secs_f64(),"value":value});let mut events=o.events.lock().unwrap();let mut stdout=std::io::stdout().lock();writeln!(stdout,"{v}").unwrap();stdout.flush().unwrap();events.push(v);}}
pub fn release(){if let Some(o)=OBS.get(){o.released.store(true,Ordering::Release);}}
pub fn events()->Vec<serde_json::Value>{OBS.get().unwrap().events.lock().unwrap().clone()}
pub fn reply_sender(id:u64,forward:std::sync::mpsc::SyncSender<crate::IndexReply>)->std::sync::mpsc::SyncSender<crate::IndexReply>{
    let(tx,rx)=std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move||{if let Ok(reply)=rx.recv(){event("actual_broker_reply",serde_json::json!({"id":id,"reply":reply}));let _=forward.send(reply);}});tx
}

mod observed{
    use super::*;
    use std::collections::HashMap;
    use fm_index::ipc::{WirePath,PROTOCOL_MAJOR,PROTOCOL_MINOR,QUEUE,encode,event_ticket,event_request};
    fn read_frame<T:serde::de::DeserializeOwned+'static>(reader:&mut impl Read)->Result<Option<T>,String>{
        let value=fm_index::ipc::read_frame::<T>(reader)?;
        if let Some(response)=value.as_ref().and_then(|v|(v as &dyn Any).downcast_ref::<Response>()){
            event("wire_decoded",serde_json::to_value(response).unwrap());
            if matches!(response,Response::Hello{..}){
                event("hold_real_hello",serde_json::to_value(response).unwrap());let o=OBS.get().unwrap();
                while !o.released.load(Ordering::Acquire){if o.start.elapsed()>Duration::from_secs(20){return Err("395 finite Hello observation gate expired".into());}std::thread::park_timeout(Duration::from_millis(2));}
                event("release_real_hello",serde_json::to_value(response).unwrap());
            }
        }Ok(value)
    }
    fn write_frame<T:serde::Serialize>(writer:&mut impl Write,value:&T)->Result<(),String>{let result=fm_index::ipc::write_frame(writer,value);if result.is_ok(){event("wire_written",serde_json::to_value(value).unwrap());}result}
    #[path="C:/FilesMate-QA/development/user-visible-repair-20261105/tab-crash-owned-observation-346-01/workspace/crates/index/src/ipc/broker.rs"]
    pub mod broker;
}
pub use observed::broker::Client;
pub fn startup(client:&Client)->Option<crate::IndexStartup>{
    client.startup().map(|s|crate::IndexStartup{key:crate::IndexStartupKey{client:s.key.client,generation:s.key.generation},phase:match s.phase{
        observed::broker::StartupPhase::Dormant=>crate::IndexStartupPhase::Dormant,
        observed::broker::StartupPhase::Opening{started}=>crate::IndexStartupPhase::Opening{started},
        observed::broker::StartupPhase::Connected{started,at}=>crate::IndexStartupPhase::Connected{started,at},
        observed::broker::StartupPhase::Retired=>crate::IndexStartupPhase::Retired,
    }})
}
pub fn bound(client:&Client,id:u64,tx:std::sync::mpsc::SyncSender<crate::IndexReply>,deadline:Instant,key:crate::IndexStartupKey)->Result<(),String>{client.inspect_connected_before(id,tx,deadline,observed::broker::StartupKey{client:key.client,generation:key.generation})}
