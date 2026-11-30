//! Serialized UI management requests. The desktop callbacks and regression tests
//! use this same admission/queue/transport path; a picker never grants write access.
use crate::IndexAction;
use fm_index::ipc::broker::{StartupWitness as IndexStartup,StartupPhase as IndexStartupPhase,StartupKey as IndexStartupKey};
use std::{collections::{HashMap,HashSet,VecDeque},time::Instant};

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum ReadPhase { #[default] Unread, Reading, Ready, Failed }
impl ReadPhase {
    pub fn label(self)->&'static str {match self {Self::Unread=>"未读取",Self::Reading=>"读取中",Self::Ready=>"已读取",Self::Failed=>"读取失败，请重试"}}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Picker {serial:u64,epoch:u64}
struct ColdRead {request:u64,owner:IndexStartupKey,deadline:Instant,view:u64,failed:bool}
#[derive(Default)]
pub struct Controller {
    pub pending:HashMap<u64,Instant>,
    pub quiet:HashSet<u64>,
    pub queue:VecDeque<IndexAction>,
    pub read_phase:ReadPhase,
    actions:HashMap<u64,IndexAction>,
    epoch:u64, serial:u64, picker:Option<Picker>,
    product_read:Option<(u64,u64,bool)>,
    cold_read:Option<ColdRead>, startup_considered:bool, reconciling:Option<u64>,
}
const BLOCKED:&str="上次请求结果尚未确认，请先读取状态核对，再重新选择或提交";
fn same(a:&IndexAction,b:&IndexAction)->bool {
    // Includes all captured identity/path guards and exclusion revisions.
    serde_json::to_value(a).ok()==serde_json::to_value(b).ok()
}
impl Controller {
    pub fn can_write(&self)->bool {self.read_phase!=ReadPhase::Failed&&self.reconciling.is_none()}
    // Navigation revokes an existing plan, but cannot consume an unattempted read
    // or return eligibility already consumed by planning or an explicit action.
    pub fn cancel_cold_reconciliation(&mut self) {self.cold_read=None;self.product_read=None;}
    /// Product owner readiness is process-local, never a legacy PID witness.
    pub fn plan_product_initial_read(&mut self,id:u64,opening:bool,view:Option<u64>,has_snapshot:bool){
        self.product_read=if opening&&!has_snapshot&&self.pending.is_empty()&&self.queue.is_empty()&&self.picker.is_none(){view.map(|v|(id,v,false))}else{None};
    }
    pub fn take_product_initial_retry(&mut self,opening:bool,view:Option<u64>,has_snapshot:bool)->bool{
        let Some((_,v,failed))=self.product_read else{return false};
        if view!=Some(v)||has_snapshot||!self.queue.is_empty()||self.picker.is_some(){self.product_read=None;return false;}
        if opening||!failed||!self.pending.is_empty(){return false;}
        self.product_read=None;true
    }
    /// Only the initial pure cold read may leave a one-shot UI-owned reconciliation.
    pub fn plan_cold_read(&mut self,request:u64,deadline:Instant,startup:Option<IndexStartup>,view:Option<u64>,has_snapshot:bool) {
        self.cold_read=None;
        if self.startup_considered{return;}
        self.startup_considered=true;
        if has_snapshot||self.read_phase!=ReadPhase::Unread||!self.pending.is_empty()||!self.queue.is_empty()||self.picker.is_some(){return;}
        let (Some(startup),Some(view))=(startup,view)else{return;};
        let owner=match startup.phase {
            IndexStartupPhase::Dormant=>{let Some(generation)=startup.key.generation.checked_add(1)else{return;};IndexStartupKey{generation,..startup.key}},
            IndexStartupPhase::Opening{..}=>startup.key,
            _=>return,
        };
        self.cold_read=Some(ColdRead{request,owner,deadline,view,failed:false});
    }
    pub fn take_cold_reconciliation(&mut self,startup:Option<IndexStartup>,view:Option<u64>,has_snapshot:bool)->Option<IndexStartupKey> {
        let plan=self.cold_read.as_ref()?;
        let valid_view=view==Some(plan.view)&&!has_snapshot&&self.queue.is_empty()&&self.picker.is_none();
        let Some(startup)=startup.filter(|_|valid_view)else{self.cold_read=None;return None;};
        if matches!(startup.phase,IndexStartupPhase::Dormant)&&!plan.failed&&startup.key.client==plan.owner.client&&startup.key.generation.checked_add(1)==Some(plan.owner.generation){return None;}
        if startup.key!=plan.owner {self.cold_read=None;return None;}
        match startup.phase {
            IndexStartupPhase::Opening{..}=>None,
            IndexStartupPhase::Connected{at,..} if at>=plan.deadline=>{
                if !plan.failed||!self.pending.is_empty(){return None;}
                let owner=plan.owner;self.cold_read=None;Some(owner)
            },
            _=>{self.cold_read=None;None},
        }
    }
    pub fn send_reconciliation(&mut self,id:u64,send:impl FnOnce(u64,IndexAction)->Result<(),String>)->Result<(),String> {
        self.reconciling=Some(id);
        let result=self.send(id,IndexAction::Inspect,false,send);
        if result.is_err(){self.reconciling=None;}
        result
    }
    pub fn begin_picker(&mut self)->Result<Picker,&'static str> {
        self.cold_read=None;self.product_read=None;self.startup_considered=true;
        if !self.can_write(){return Err(BLOCKED);}
        if self.picker.is_some(){return Err("请完成当前选择");}
        self.serial=self.serial.wrapping_add(1);
        let token=Picker{serial:self.serial,epoch:self.epoch};self.picker=Some(token);Ok(token)
    }
    pub fn finish_picker(&mut self,token:Picker,actions:Vec<IndexAction>)->Result<usize,&'static str> {
        if self.picker!=Some(token){return Err("此选择已处理或过期，未重复提交");}
        self.picker=None;
        if token.epoch!=self.epoch||!self.can_write(){return Err(BLOCKED);}
        self.enqueue(actions)
    }
    pub fn enqueue(&mut self,actions:Vec<IndexAction>)->Result<usize,&'static str> {
        self.cold_read=None;self.product_read=None;self.startup_considered=true;
        if !self.can_write(){return Err(BLOCKED);}
        if self.pending.keys().any(|id|!self.quiet.contains(id)){return Err("请等待当前索引操作完成；本次未提交");}
        let mut added=Vec::new();
        for action in actions {
            if matches!(action,IndexAction::Inspect){continue;}
            if !self.queue.iter().chain(self.actions.values()).chain(added.iter()).any(|a|same(a,&action)){added.push(action);}
        }
        if self.queue.len()+added.len()>64{return Err("等待队列已满，请稍后重新提交");}
        let count=added.len();self.queue.extend(added);Ok(count)
    }
    /// The final transport boundary rechecks write admission, even for dequeued work.
    pub fn send(&mut self,id:u64,action:IndexAction,background:bool,send:impl FnOnce(u64,IndexAction)->Result<(),String>)->Result<(),String> {
        if self.product_read.is_some_and(|(request,_,_)|request!=id)||!matches!(action,IndexAction::Inspect){self.product_read=None;}
        if self.cold_read.as_ref().is_some_and(|plan|plan.request!=id)||!matches!(action,IndexAction::Inspect){self.cold_read=None;self.product_read=None;self.startup_considered=true;}
        if !self.pending.is_empty(){return Err("请等待当前索引请求结束".into());}
        if !matches!(action,IndexAction::Inspect)&&!self.can_write(){return Err(BLOCKED.into());}
        self.pending.insert(id,Instant::now());if background{self.quiet.insert(id);}
        self.actions.insert(id,action.clone());
        if let Err(error)=send(id,action){self.finish(id,false);return Err(error);}Ok(())
    }
    pub fn drain(&mut self,id:u64,send:impl FnOnce(u64,IndexAction)->Result<(),String>)->Result<bool,String> {
        if !self.pending.is_empty(){return Ok(false);}
        if !self.can_write(){self.queue.clear();return Err(BLOCKED.into());}
        let Some(action)=self.queue.pop_front()else{return Ok(false);};
        self.send(id,action,false,send)?;Ok(true)
    }
    pub fn finish(&mut self,id:u64,success:bool)->Option<bool> {
        self.pending.remove(&id)?;let background=self.quiet.remove(&id);self.actions.remove(&id);
        if let Some((request,_,failed))=self.product_read.as_mut(){if *request==id{*failed=!success;}}
        if success{self.product_read=None;}

        if self.reconciling==Some(id){self.reconciling=None;}
        if let Some(plan)=self.cold_read.as_mut() {
            if plan.request==id {plan.failed=!success;}
            if success||!self.queue.is_empty()||self.picker.is_some(){self.cold_read=None;}
        }
        if success {self.read_phase=ReadPhase::Ready;}
        else {self.read_phase=ReadPhase::Failed;self.epoch=self.epoch.wrapping_add(1);self.queue.clear();}
        Some(background)
    }
    pub fn receive(&mut self,reply:&crate::IndexReply)->Option<bool> {self.finish(reply.request,reply.result.is_ok())}
    pub fn expire(&mut self,id:u64)->Option<bool> {self.finish(id,false)}
    /// Exclusion requests share the same unknown-result latch and pending slot.
    pub fn begin_external(&mut self,id:u64,write:bool)->Result<(),String> {
        self.cold_read=None;self.product_read=None;self.startup_considered=true;
        if !self.pending.is_empty()||!self.queue.is_empty(){return Err("请等待当前索引请求结束".into());}
        if write&&!self.can_write(){return Err(BLOCKED.into());}
        self.pending.insert(id,Instant::now());Ok(())
    }
}

#[cfg(test)]mod tests {
    use super::*;use fm_contracts::{FileId,LocatedFile};
    fn file(n:u64)->LocatedFile {LocatedFile{id:FileId{volume:1,object:n},path:format!("C:/private/{n}").into()}}
    fn reply(id:u64)->crate::IndexReply {crate::IndexReply{request:id,result:Ok(crate::IndexStatus{schema:4,database_bytes:0,budget_bytes:1,automatic_capacity:false,configured_budget_bytes:None,startup_recovery:None,storage:None,roots:vec![],exclusions:Default::default()})}}
    #[test]fn quiet_inspect_picker_and_current_directory_are_dispatched_exactly_once() {
        let mut c=Controller::default();let mut sent=Vec::new();let picker=c.begin_picker().unwrap();
        c.send(1,IndexAction::Inspect,true,|_,a|{sent.push(a);Ok(())}).unwrap();
        assert_eq!(c.finish_picker(picker,vec![IndexAction::Register(file(1))]).unwrap(),1);
        assert!(c.finish_picker(picker,vec![IndexAction::Register(file(1))]).is_err());
        assert_eq!(c.enqueue(vec![IndexAction::Register(file(1))]).unwrap(),0);
        assert!(!c.drain(2,|_,_|panic!("inspect pending")).unwrap());c.receive(&reply(1)).unwrap();
        assert!(c.drain(2,|_,a|{sent.push(a);Ok(())}).unwrap());
        assert!(c.enqueue(vec![IndexAction::Register(file(2))]).unwrap_err().contains("未提交"));
        c.finish(2,true);assert!(!c.drain(3,|_,_|panic!("duplicate")).unwrap());
        assert_eq!(sent.len(),2);assert!(matches!(&sent[1],IndexAction::Register(f) if *f==file(1)));
    }
    #[test]fn disk_and_replace_picker_cannot_cross_timeout_error_or_exclusion_unknown() {
        for action in [IndexAction::Register(file(1)),IndexAction::Replace{old:file(1),new:file(2)}] {
            for external in [false,true] {
                let mut c=Controller::default();let picker=c.begin_picker().unwrap();
                if external{c.begin_external(1,true).unwrap();}else{c.send(1,IndexAction::Inspect,true,|_,_|Ok(())).unwrap();}
                if external {c.expire(1).unwrap();}else{c.receive(&crate::IndexReply{request:1,result:Err("read failed".into())}).unwrap();}
                assert!(c.finish_picker(picker,vec![action.clone()]).is_err());
                assert!(c.send(2,action.clone(),false,|_,_|panic!("blocked write")).is_err());
                c.send(3,IndexAction::Inspect,false,|_,_|Ok(())).unwrap();c.finish(3,true);
                assert!(!c.drain(4,|_,_|panic!("no automatic replay")).unwrap());
                let fresh=c.begin_picker().unwrap();assert_eq!(c.finish_picker(fresh,vec![action.clone()]).unwrap(),1);
                assert!(c.drain(5,|_,_|Ok(())).unwrap());
            }
        }
    }
    #[test]fn failed_capture_remains_revoked_even_after_successful_explicit_read() {
        let mut c=Controller::default();let picker=c.begin_picker().unwrap();c.begin_external(1,true).unwrap();c.finish(1,false);
        assert!(c.begin_external(2,true).is_err());c.send(3,IndexAction::Inspect,false,|_,_|Ok(())).unwrap();c.finish(3,true);
        assert!(c.finish_picker(picker,vec![IndexAction::Register(file(1))]).is_err());
        assert!(c.queue.is_empty());
    }
    #[test]fn bounded_batch_stops_on_transport_failure_and_late_reply_cannot_unlock() {
        let mut c=Controller::default();let p=c.begin_picker().unwrap();assert!(c.finish_picker(p,(0..65).map(|i|IndexAction::Register(file(i))).collect()).is_err());
        c.enqueue(vec![IndexAction::Register(file(1)),IndexAction::Register(file(2))]).unwrap();
        assert!(c.drain(1,|_,_|Err("transport stopped".into())).is_err());assert!(c.queue.is_empty());
        assert_eq!(c.finish(1,true),None);assert!(!c.can_write());
    }
}

#[cfg(test)]
#[test]
fn budget_double_click_is_serialized_and_failure_requires_status_refresh() {
    let mut c=Controller::default();let action=IndexAction::SetStorageBudget{expected_budget_bytes:512*1024*1024,budget_bytes:1024*1024*1024};
    assert_eq!(c.enqueue(vec![action.clone()]).unwrap(),1);assert_eq!(c.enqueue(vec![action.clone()]).unwrap(),0);
    let mut sends=0;assert!(c.drain(991,|_,_|{sends+=1;Ok(())}).unwrap());assert!(c.enqueue(vec![action.clone()]).is_err());assert_eq!(sends,1);
    c.finish(991,false);assert!(!c.can_write());assert!(c.enqueue(vec![action.clone()]).is_err());
    c.send(992,IndexAction::Inspect,false,|_,_|Ok(())).unwrap();c.finish(992,true);assert!(c.can_write());assert_eq!(c.enqueue(vec![action]).unwrap(),1);
}

#[cfg(test)]mod product_initial_read_tests{
 use super::*;
 #[test]fn expired_initial_inspect_gets_one_fresh_retry_not_late_reply(){
  let mut c=Controller::default();c.plan_product_initial_read(1,true,Some(7),false);
  c.send(1,IndexAction::Inspect,false,|_,_|Ok(())).unwrap();c.expire(1);
  assert_eq!(c.finish(1,true),None);assert_eq!(c.read_phase,ReadPhase::Failed);
  assert!(!c.take_product_initial_retry(true,Some(7),false));
  assert!(c.take_product_initial_retry(false,Some(7),false));assert!(!c.take_product_initial_retry(false,Some(7),false));
  c.send(2,IndexAction::Inspect,false,|_,a|{assert!(matches!(a,IndexAction::Inspect));Ok(())}).unwrap();c.finish(2,true);
  assert_eq!(c.read_phase,ReadPhase::Ready);assert!(c.queue.is_empty());
 }
 #[test]fn repeated_initialization_polls_expire_and_invalidate_only_once(){
  let mut c=Controller::default();c.plan_product_initial_read(1,true,Some(7),false);c.send(1,IndexAction::Inspect,false,|_,_|Ok(())).unwrap();
  c.pending.insert(1,Instant::now()-std::time::Duration::from_secs(11));let mut invalidations=0;
  for _ in 0..100{
   let expired=c.pending.iter().filter(|(_,t)|t.elapsed()>std::time::Duration::from_secs(10)).map(|(id,_)|*id).collect::<Vec<_>>();
   for id in expired{assert!(c.expire(id).is_some());invalidations+=1;}
   assert!(!c.take_product_initial_retry(true,Some(7),false));
  }
  assert_eq!(invalidations,1);assert_eq!(c.read_phase,ReadPhase::Failed);
 }
 #[test]fn delayed_initialization_failure_is_not_retried_forever(){
  let mut c=Controller::default();c.plan_product_initial_read(1,true,Some(7),false);c.send(1,IndexAction::Inspect,false,|_,_|Ok(())).unwrap();
  c.pending.insert(1,Instant::now()-std::time::Duration::from_secs(11));assert!(c.pending[&1].elapsed()>std::time::Duration::from_secs(10));c.expire(1);
  assert!(c.take_product_initial_retry(false,Some(7),false));c.plan_product_initial_read(2,false,Some(7),false);c.send(2,IndexAction::Inspect,false,|_,_|Ok(())).unwrap();
  let result=c.receive(&crate::IndexReply{request:2,result:Err("catalog lock held by another instance".into())});assert_eq!(result,Some(false));assert_eq!(c.read_phase,ReadPhase::Failed);
  assert!(!c.take_product_initial_retry(false,Some(7),false));
  // An explicit later read during opening is independently eligible.
  c.plan_product_initial_read(3,true,Some(7),false);c.send(3,IndexAction::Inspect,false,|_,_|Ok(())).unwrap();c.expire(3);assert!(c.take_product_initial_retry(false,Some(7),false));
 }
 #[test]fn navigation_or_new_request_revokes_initial_retry(){
  for navigate in [true,false]{let mut c=Controller::default();c.plan_product_initial_read(1,true,Some(7),false);c.send(1,IndexAction::Inspect,false,|_,_|Ok(())).unwrap();c.expire(1);
   if navigate{c.cancel_cold_reconciliation();}else{c.send(2,IndexAction::Inspect,false,|_,_|Ok(())).unwrap();c.expire(2);}
   assert!(!c.take_product_initial_retry(false,Some(7),false));assert_eq!(c.finish(1,true),None);
  }
 }
 #[test]fn view_change_cannot_reconcile_or_replay_writes(){
  let mut c=Controller::default();c.plan_product_initial_read(1,true,Some(7),false);c.send(1,IndexAction::Inspect,false,|_,_|Ok(())).unwrap();c.expire(1);
  assert!(!c.take_product_initial_retry(false,Some(8),false));assert!(!c.take_product_initial_retry(false,Some(7),false));assert!(c.queue.is_empty());assert!(!c.can_write());
 }
}
