//! Ephemeral recursive-size ordering evidence. Never writes Entry/node metadata.
use crate::folder_size::{Binding,CacheProof,Measurement,Status};
use fm_contracts::{LocatedFile,RowId};
use rusqlite::{Connection,params};
use std::{collections::BTreeMap,time::Instant};
pub const LIMIT:usize=8192;
pub const SCHEMA:&str="CREATE TEMP TABLE fm_folder_size_order(row_id INTEGER PRIMARY KEY,bytes INTEGER NOT NULL); CREATE TEMP TABLE fm_folder_size_input(volume INTEGER,object INTEGER,path BLOB,bytes INTEGER);";
#[derive(Clone,Debug)]
pub struct Value { file:LocatedFile,bytes:i64,proof:CacheProof,deadline:Instant }
fn exact_bytes(status:&Status,bytes:u64,proof_valid:bool,deadline:Instant,now:Instant)->Option<i64>{
    (matches!(status,Status::Complete)&&proof_valid&&now<deadline).then(||i64::try_from(bytes).ok()).flatten()
}
impl Value {
    // Producers transfer the ORIGINAL proof/deadline. No constructor renews either.
    pub fn from_measurement(m:&Measurement,proof:CacheProof,deadline:Instant)->Option<Self>{
        let now=Instant::now();let deadline=deadline.min(proof.deadline());
        let bytes=exact_bytes(&m.status,m.bytes,proof.valid_at(now),deadline,now)?;
        Some(Self{file:m.directory.clone(),bytes,proof,deadline})
    }
    pub fn signature(&self)->(LocatedFile,i64,Instant){(self.file.clone(),self.bytes,self.deadline)}
    pub fn file(&self)->&LocatedFile{&self.file}
    fn valid(&self,now:Instant)->bool {now<self.deadline&&self.proof.valid_at(now)}
}
#[derive(Clone,Debug)]
pub struct Publication {pub binding:Binding,pub query_generation:u64,pub root:LocatedFile,pub sequence:u64,pub values:Vec<Value>}
#[derive(Clone,Debug)]
pub struct Receipt {pub ticket:fm_contracts::Ticket,pub query_generation:u64,pub sequence:u64,pub revision:u64}
#[derive(Default)]
pub(crate) struct Store {
    panels:BTreeMap<u64,Publication>,current:Option<(fm_contracts::Ticket,u64)>,
    pending:BTreeMap<u64,(u64,std::sync::mpsc::SyncSender<Result<Receipt,String>>)>,
    projected:Option<(fm_contracts::Ticket,u64,u64)>,
}
impl Store {
    /// Caller must first validate the live actor ticket/query/root/content epoch.
    pub(crate) fn replace(&mut self,value:Publication)->Result<(),String>{
        let panel=value.binding.ticket.session;
        if value.values.len()>LIMIT{return Err("Folder size ordering evidence exceeds bounded capacity".into());}
        if self.panels.get(&panel).is_some_and(|old|old.binding==value.binding&&old.sequence>=value.sequence){return Err("Stale folder size ordering publication".into());}
        let used:usize=self.panels.iter().filter(|(id,_)|**id!=panel).map(|(_,p)|p.values.len()).sum();
        if used+value.values.len()>LIMIT{return Err("Folder size ordering evidence capacity is occupied".into());}
        self.panels.insert(panel,value);Ok(())
    }
    pub(crate) fn context(&mut self,ticket:fm_contracts::Ticket,query:u64){self.current=Some((ticket,query));self.projected=None;}
    /// Only called by the actor after admitting a membership-preserving Options command.
    /// Rebinding never renews a proof or acknowledges an earlier query's sender.
    pub(crate) fn rebind_query(&mut self,ticket:fm_contracts::Ticket,from:u64,to:u64) {
        if to <= from { return; }
        let panel=ticket.session;
        self.pending.remove(&panel);
        if let Some(p)=self.panels.get_mut(&panel).filter(|p|p.binding.ticket==ticket&&p.query_generation==from) {
            p.query_generation=to;
        } else {
            self.panels.remove(&panel);
        }
    }
    pub(crate) fn close(&mut self,panel:u64){self.panels.remove(&panel);self.pending.remove(&panel);}
    pub(crate) fn await_projection(&mut self,panel:u64,sequence:u64,reply:std::sync::mpsc::SyncSender<Result<Receipt,String>>){self.pending.insert(panel,(sequence,reply));}
    pub(crate) fn projected(&mut self,ticket:fm_contracts::Ticket,query:u64,revision:u64){
        let Some((owner,q,sequence))=self.projected.take()else{return;};
        if owner!=ticket||q!=query{return;}
        if self.pending.get(&ticket.session).is_some_and(|(s,_)|*s==sequence){
            if let Some((_,reply))=self.pending.remove(&ticket.session){let _=reply.try_send(Ok(Receipt{ticket,query_generation:query,sequence,revision}));}
        }
    }
    pub(crate) fn snapshot(&mut self,panel:u64,root:&LocatedFile,epoch:u64)->Vec<Value>{
        let now=Instant::now();
        let current=self.current;self.projected=None;
        let Some(p)=self.panels.get_mut(&panel).filter(|p|p.root==*root&&p.binding.revision==epoch&&current==Some((p.binding.ticket,p.query_generation)))else{return Vec::new();};
        p.values.retain(|v|v.valid(now));self.projected=Some((p.binding.ticket,p.query_generation,p.sequence));p.values.clone()
    }
}
/// A stable SQL snapshot for the complete accepted sort scope, before paging.
/// FileId AND path must match current node identity; proof alone cannot authorize
/// stale catalog membership. Reparse/unavailable rows never become numeric.
pub(crate) fn prepare(db:&Connection,root:RowId,values:&[Value],direct_children:bool)->rusqlite::Result<()>{
    db.execute_batch("DELETE FROM fm_folder_size_order; DELETE FROM fm_folder_size_input;")?;
    if values.is_empty(){return Ok(());}
    let mut insert=db.prepare("INSERT INTO fm_folder_size_input VALUES(?1,?2,?3,?4)")?;
    for v in values {
        let path=crate::catalog::raw(&v.file.path);
        insert.execute(params![v.file.id.volume as i64,v.file.id.object as i64,path,v.bytes])?;
    }
    drop(insert);
    // Probe existing (parent, volume, object) index once per proven input; the
    // exact path, availability and non-reparse checks still apply before sorting.
    let sql=if direct_children {
        "INSERT OR REPLACE INTO fm_folder_size_order SELECT n.id,v.bytes FROM fm_folder_size_input v CROSS JOIN node n ON n.parent=?1 AND n.volume=v.volume AND n.object=v.object AND n.path=v.path WHERE n.dir=1 AND n.link=0 AND n.available=1"
    } else {
        "WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id) INSERT OR REPLACE INTO fm_folder_size_order SELECT n.id,v.bytes FROM node n JOIN fm_folder_size_input v ON n.volume=v.volume AND n.object=v.object AND n.path=v.path WHERE n.id IN(SELECT id FROM scope) AND n.dir=1 AND n.link=0 AND n.available=1"
    };
    db.execute(sql,[root.0])?;
    Ok(())
}
/// Call immediately before committing the projection. False must roll back/yield;
/// do not publish an ordering computed while continuity became invalid.
pub(crate) fn still_valid(values:&[Value])->bool{let now=Instant::now();values.iter().all(|v|v.valid(now))}
#[cfg(test)]
mod tests {
    use super::*;use std::time::Duration;
    #[test] fn empty_publication_does_not_touch_node_tree(){let db=Connection::open_in_memory().unwrap();db.execute_batch(SCHEMA).unwrap();for direct in [false,true] {prepare(&db,RowId(99),&[],direct).unwrap();}}
    #[test] fn receipt_requires_matching_projected_publication(){
        let ticket=fm_contracts::Ticket{session:1,lane:fm_contracts::Lane::Directory,generation:1};
        let root=LocatedFile{id:fm_contracts::FileId{volume:1,object:2},path:"owned/root".into()};
        let mut s=Store::default();s.replace(Publication{binding:Binding{ticket,revision:7},query_generation:3,root:root.clone(),sequence:44,values:vec![]}).unwrap();
        let(tx,rx)=std::sync::mpsc::sync_channel(1);s.await_projection(1,44,tx);s.projected(ticket,3,8);assert!(matches!(rx.try_recv(),Err(std::sync::mpsc::TryRecvError::Empty)));
        s.context(ticket,3);s.snapshot(1,&root,7);s.projected(ticket,4,9);assert!(matches!(rx.try_recv(),Err(std::sync::mpsc::TryRecvError::Empty)));
        s.context(ticket,3);s.snapshot(1,&root,7);s.projected(ticket,3,10);let r=rx.try_recv().unwrap().unwrap();assert_eq!((r.sequence,r.revision),(44,10));assert_eq!(r.ticket,ticket);
    }
    #[test] fn rebind_keeps_current_evidence_and_cannot_ack_the_old_query(){
        let t=fm_contracts::Ticket{session:1,lane:fm_contracts::Lane::Directory,generation:1};
        let root=LocatedFile{id:fm_contracts::FileId{volume:1,object:2},path:"owned/root".into()};
        let mut s=Store::default();
        s.replace(Publication{binding:Binding{ticket:t,revision:7},query_generation:3,root:root.clone(),sequence:44,values:vec![]}).unwrap();
        let(tx,rx)=std::sync::mpsc::sync_channel(1);s.await_projection(1,44,tx);
        s.rebind_query(t,3,4);
        assert!(matches!(rx.try_recv(),Err(std::sync::mpsc::TryRecvError::Disconnected)));
        s.context(t,4);s.snapshot(1,&root,8);assert!(s.projected.is_none(),"changed content epoch is not reusable");
        s.context(t,4);s.snapshot(1,&root,7);assert_eq!(s.projected,Some((t,4,44)));
        s.context(t,3);s.snapshot(1,&root,7);assert!(s.projected.is_none());
        let mut other=t;other.generation+=1;s.context(other,4);s.snapshot(1,&root,7);assert!(s.projected.is_none());
    }
    #[test] fn only_complete_zero_is_zero(){let n=Instant::now();let d=n+Duration::from_secs(1);assert_eq!(exact_bytes(&Status::Complete,0,true,d,n),Some(0));for status in [Status::Partial,Status::Cancelled]{assert_eq!(exact_bytes(&status,0,true,d,n),None);}}
    #[test] fn expired_invalid_and_unrepresentable_are_unknown(){let n=Instant::now();assert_eq!(exact_bytes(&Status::Complete,7,true,n,n),None);assert_eq!(exact_bytes(&Status::Complete,7,false,n+Duration::from_secs(1),n),None);assert_eq!(exact_bytes(&Status::Complete,u64::MAX,true,n+Duration::from_secs(1),n),None);}
}

#[cfg(all(test,windows))]
mod native_tests {
    use super::*;use crate::folder_size::{Client,Request,Mode,Limits};
    use fm_contracts::{Cancel,Ticket,Lane};use std::time::Duration;
    #[test]
    fn producer_proof_scope_and_epoch_query_gate_are_real() {
        let base=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required")).join("size-order-native");
        std::fs::create_dir(&base).unwrap();let dir=base.join("empty");std::fs::create_dir(&dir).unwrap();
        let root=fm_platform_windows::locate(&base).unwrap();let file=fm_platform_windows::locate(&dir).unwrap();
        let binding=Binding{ticket:Ticket{session:7505,lane:Lane::Directory,generation:1},revision:17};
        let (rx,proofs)=Client::shared().unwrap().submit_cached_with_coverage(Request{id:1,binding,mode:Mode::Single,directories:vec![file.clone()],limits:Limits::default(),cancel:Cancel::default()},Vec::new(),Some(root.clone())).unwrap();
        let response=rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let measurements=response.measurements;let m=&measurements[0];assert_eq!(m.status,Status::Complete);assert_eq!(m.bytes,0);
        let proof=proofs.get(&file).expect("native recursive continuity proof");
        let value=Value::from_measurement(m,proof,Instant::now()+Duration::from_secs(300)).unwrap();
        let mut store=Store::default();store.replace(Publication{binding,query_generation:2,root:root.clone(),sequence:1,values:vec![value]}).unwrap();
        store.context(binding.ticket,2);assert_eq!(store.snapshot(7505,&root,17).len(),1);
        store.context(binding.ticket,3);assert!(store.snapshot(7505,&root,17).is_empty());
        let mut newer=binding.ticket;newer.generation+=1;store.context(newer,2);assert!(store.snapshot(7505,&root,17).is_empty());
        store.context(binding.ticket,2);assert!(store.snapshot(7505,&root,18).is_empty());
        let snapshot=store.snapshot(7505,&root,17);assert!(still_valid(&snapshot));
        std::fs::write(dir.join("new.txt"),b"owned").unwrap();
        let end=Instant::now()+Duration::from_secs(3);while still_valid(&snapshot){assert!(Instant::now()<end,"native proof did not invalidate");std::thread::sleep(Duration::from_millis(5));}
        assert!(store.snapshot(7505,&root,17).is_empty());
        store.close(7505);assert!(store.panels.is_empty());
    }
}
