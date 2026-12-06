//! One routing boundary: normal product commands never fall back to the legacy writer.
use crate::{IndexReply,IndexStartup,IndexStartupKey};
use std::{sync::mpsc::SyncSender,time::Instant};
#[derive(Clone)]
pub(crate) enum IndexRoute {
    Legacy(fm_index::ipc::broker::Client),
    #[cfg(all(windows,feature="experimental-compact-index"))]
    Product(crate::compact_product_owner::Client),
}
impl IndexRoute {
    // Compact actors share the process-local read interlock. Attaching them as a
    // remote participant would pause the same interlock recursively.
    pub fn attach_remote_reads(&self)->Result<(),String>{match self {
        Self::Legacy(c)=>fm_contracts::file_reads().attach(std::sync::Arc::new(c.clone())),
        #[cfg(all(windows,feature="experimental-compact-index"))] Self::Product(_)=>Ok(()),
    }}
    pub fn is_product(&self)->bool {match self {Self::Legacy(_)=>false,#[cfg(all(windows,feature="experimental-compact-index"))] Self::Product(_)=>true}}
    pub fn is_external_only(&self)->bool{match self{Self::Legacy(_)=>false,#[cfg(all(windows,feature="experimental-compact-index"))] Self::Product(c)=>c.is_external_only()}}
    pub fn send(&self,command:fm_index::Command)->Result<(),String>{
        #[cfg(all(windows,feature="experimental-native-filename-index"))]
        let command=match crate::lertaro_query::route(command)?{Some(command)=>command,None=>return Ok(())};
        match self {
        Self::Legacy(c)=>c.send(command),
        #[cfg(all(windows,feature="experimental-compact-index"))] Self::Product(c)=>c.send(command),
    }}
    pub fn pid(&self)->u32 {match self {Self::Legacy(c)=>c.metrics().pid,#[cfg(all(windows,feature="experimental-compact-index"))] Self::Product(c)=>c.pid().unwrap_or(0)}}
    pub fn opening(&self)->bool {match self {Self::Legacy(c)=>c.metrics().opening,#[cfg(all(windows,feature="experimental-compact-index"))] Self::Product(c)=>c.opening()}}
    pub fn startup(&self)->Option<IndexStartup>{match self {Self::Legacy(c)=>c.startup(),#[cfg(all(windows,feature="experimental-compact-index"))] Self::Product(_)=>None}}
    pub fn inspect_before(&self,request:u64,reply:SyncSender<IndexReply>,deadline:Instant)->Result<(),String>{
        if Instant::now()>=deadline{return Err("Index inspection deadline expired before admission".into());}
        match self {Self::Legacy(c)=>c.inspect_before(request,reply,deadline),
            #[cfg(all(windows,feature="experimental-compact-index"))] Self::Product(c)=>c.manage_index(request,crate::IndexAction::Inspect,reply),}
    }
    pub fn inspect_connected_before(&self,request:u64,reply:SyncSender<IndexReply>,deadline:Instant,owner:IndexStartupKey)->Result<(),String>{match self {
        Self::Legacy(c)=>c.inspect_connected_before(request,reply,deadline,owner),
        #[cfg(all(windows,feature="experimental-compact-index"))] Self::Product(_)=>Err("Legacy startup witness cannot reconcile the product index; refresh current status".into()),
    }}
    pub fn abort_background(&self)->Result<(),String>{match self {Self::Legacy(c)=>c.abort_background(),#[cfg(all(windows,feature="experimental-compact-index"))] Self::Product(_)=>Err("新索引没有独立服务可重启；请读取状态，或关闭所有 FilesMate 窗口后重新打开。此操作未取消构建。".into())}}
    /// Product owner is closed and joined once by the normal application startup owner.
    pub fn shutdown(&self){match self {Self::Legacy(c)=>c.shutdown(),#[cfg(all(windows,feature="experimental-compact-index"))] Self::Product(_)=>{}}}
}

#[cfg(all(test,windows,feature="experimental-compact-index"))]
mod tests {
    use super::*;
    #[test]
    fn empty_product_inspection_uses_owner_without_legacy_worker_or_quota_lock() {
        let root=std::env::temp_dir().join(format!("fm-product-route-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();
        let owner=crate::compact_product_owner::Client::start(crate::compact_product_owner::Config{data_directory:root.clone(),protected_directories:vec![]}).unwrap();
        let route=IndexRoute::Product(owner.clone());
        assert!(route.is_product());assert_eq!(route.pid(),0);assert!(route.startup().is_none());
        route.attach_remote_reads().unwrap();
        assert!(route.abort_background().unwrap_err().contains("未取消构建"));
        let(tx,rx)=std::sync::mpsc::sync_channel(1);
        route.inspect_before(73,tx,Instant::now()+std::time::Duration::from_secs(5)).unwrap();
        let reply=rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();assert_eq!(reply.request,73);
        let status=reply.result.unwrap();assert!(status.roots.is_empty());assert!(status.automatic_capacity);assert!(status.startup_recovery.is_none());
        route.shutdown(); // Must not close the product owner behind main's lifetime guard.
        let(tx,rx)=std::sync::mpsc::sync_channel(1);
        route.inspect_before(74,tx,Instant::now()+std::time::Duration::from_secs(5)).unwrap();
        assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().result.is_ok());
        assert!(!root.join("index-v2").exists());
        owner.shutdown(std::time::Duration::from_secs(5)).unwrap();
    }
}
