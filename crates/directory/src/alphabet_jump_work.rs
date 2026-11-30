//! A single explicit alphabet request. No background prewarming.
use super::*;
use crate::alphabet_jump::{AlphabetPrefix, Sections};
type Reply = SyncSender<std::result::Result<Sections, String>>;
const CHANGED:&str="目录已变化，请重新选择字母。";
const BUSY:&str="定位尚未完成，再点同一字母可继续。";
const DEADLINE:Duration=Duration::from_millis(2500);
const SLICE:Duration=Duration::from_millis(1);
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Key{ticket:Ticket,revision:u64,query:u64,cache_epoch:u64,root:RowId}
impl Key{
    fn capture(p:&Panel)->Self{Self{ticket:p.ticket,revision:p.revision,query:p.query_generation,cache_epoch:p.cache_epoch,root:p.root}}
    fn current(self,p:&Panel)->bool{
        self==Self::capture(p)&&!p.projection_dirty
            &&!p.dead&&!p.cancel.is_cancelled()&&!matches!(p.state,LoadState::Failed(_))
    }
}
struct Pending{
    key:Key,reply:Reply,deadline:Instant,
    #[cfg(feature="experimental-compact-index")] scope:Option<Arc<SessionAdmission>>,
}
impl Pending{
    fn deadline_for(old:Option<&Self>,key:Key,now:Instant)->Instant {
        old.filter(|r|r.key==key).map_or(now+DEADLINE,|r|r.deadline)
    }
    fn revoked(&self)->bool{
        #[cfg(feature="experimental-compact-index")]
        if self.scope.as_ref().is_some_and(|cap|cap.revoked.load(Ordering::Acquire)||cap.superseded.load(Ordering::Acquire)){return true;}
        false
    }
    fn matches(&self,panels:&HashMap<u64,Panel>)->bool{
        !self.revoked()&&panels.get(&self.key.ticket.session).is_some_and(|p|self.key.current(p))
    }
}
#[derive(Default)]
pub(super) struct State{
    prefix:Option<(Key,AlphabetPrefix)>,
    pending:Option<Pending>,
}
impl State{
    pub(super) fn wants_slice(&self,panels:&HashMap<u64,Panel>,now:Instant)->bool{
        self.pending.as_ref().is_some_and(|r|r.deadline>now&&r.matches(panels))
    }
    pub(super) fn expire(&mut self,panels:&HashMap<u64,Panel>,now:Instant){
        if self.prefix.as_ref().is_some_and(|(key,_)|!panels.get(&key.ticket.session).is_some_and(|p|key.current(p))){
            self.prefix=None;
        }
        if let Some(r)=self.pending.as_ref(){
            let invalid=!r.matches(panels);
            if invalid||r.deadline<=now{
                let r=self.pending.take().unwrap();
                if invalid{self.prefix=None;}
                let _=r.reply.try_send(Err(if invalid{CHANGED}else{BUSY}.into()));
            }
        }
    }
    pub(super) fn queue(&mut self,panels:&HashMap<u64,Panel>,ticket:Ticket,revision:u64,query:u64,
        reply:Reply,now:Instant,#[cfg(feature="experimental-compact-index")] scope:Option<Arc<SessionAdmission>>){
        self.expire(panels,now);
        let Some(p)=panels.get(&ticket.session)else{let _=reply.try_send(Err(CHANGED.into()));return;};
        let key=Key::capture(p);
        if key.ticket!=ticket||key.revision!=revision||key.query!=query||!key.current(p){
            let _=reply.try_send(Err(CHANGED.into()));return;
        }
        let deadline=Pending::deadline_for(self.pending.as_ref(),key,now);
        // Replacement drops the old private reply; never steer to a superseded group.
        if self.prefix.as_ref().is_none_or(|(old,_)|*old!=key){self.prefix=Some((key,AlphabetPrefix::default()));}
        self.pending=Some(Pending{key,reply,deadline,#[cfg(feature="experimental-compact-index")] scope});
    }
    pub(super) fn step(&mut self,catalog:&Catalog,panels:&HashMap<u64,Panel>,preempt:impl Fn()->bool){
        let now=Instant::now();
        self.expire(panels,now);
        let Some(job)=self.pending.as_ref()else{return;};
        if preempt(){return;}
        let slice_end=now+SLICE;
        let (_,prefix)=self.prefix.as_mut().expect("queued alphabet work owns a prefix");
        let result=catalog.alphabet_slice(job.key.ticket.session,prefix,
            ||preempt()||job.revoked()||Instant::now()>=slice_end);
        if preempt(){return;}
        if !job.matches(panels){self.expire(panels,Instant::now());return;}
        if Instant::now()>=job.deadline{self.expire(panels,Instant::now());return;}
        let answer=prefix.positions();
        let result=match result{
            Ok(())=>answer.map(Ok),
            Err(_)=>{ self.prefix=None;Some(Err("暂时无法定位，请再试。".into()))},
        };
        if let Some(value)=result{
            let job=self.pending.take().unwrap();
            let _=job.reply.try_send(value);
        }
    }
}

#[cfg(test)]mod tests{
    use super::*;
    #[test]fn same_projection_replacement_does_not_extend_deadline(){
        let now=Instant::now();
        let key=Key{ticket:Ticket{session:1,lane:Lane::Directory,generation:1},revision:4,query:7,cache_epoch:9,root:RowId(2)};
        let (reply,_rx)=mpsc::sync_channel(1);
        let pending=Pending{key,reply,deadline:now+DEADLINE,#[cfg(feature="experimental-compact-index")] scope:None};
        let next=now+Duration::from_millis(2000);
        assert_eq!(Pending::deadline_for(Some(&pending),key,next),now+DEADLINE);
        assert_eq!(Pending::deadline_for(Some(&pending),Key{revision:5,..key},next),next+DEADLINE);
        assert_eq!(Pending::deadline_for(None,key,next),next+DEADLINE);
    }
}
