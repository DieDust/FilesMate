use super::*;
use fm_directory::folder_size::FailureKind;
const COOLDOWN:Duration=Duration::from_secs(60);
const MAX_AUTOMATIC_FAILURES:u8=3;
pub(super) struct TerminalRecord{pub binding:Binding,pub root:LocatedFile,pub value:Measurement,pub at:Instant,pub failures:u8,pub due:bool,pub retryable:bool,pub retry_reset:bool}
fn retryable(value:&Measurement)->bool{
    if value.problems.iter().any(|p|matches!(p.stage,Stage::TimeBudget|Stage::EntryBudget|Stage::DepthBudget|Stage::ByteOverflow)||matches!(p.os_code,Some(1|50|87))){return false;}
    match &value.status{
        Status::Failed(p)=>p.kind==FailureKind::NativeIo&&!matches!(p.os_code,Some(1|50|87)),
        Status::Partial=>value.problems.iter().any(|p|p.kind==FailureKind::NativeIo||p.stage==Stage::Response),
        _=>false
    }
}
impl Controller{
    pub fn terminal_overflow_paused(&self,b:Binding)->bool{self.terminal_overflow.get(&b.ticket.session)==Some(&b.ticket)}

    pub fn terminal_retry_hint(&self,b:Binding,file:&LocatedFile)->Option<String>{
        let r=self.terminal_history.get(&(b.ticket.session,key(file))).filter(|r|r.binding.ticket==b.ticket&&r.value.directory==*file)?;
        if r.retry_reset { return Some(fm_settings::localization::tr("上次结果仅供参考，正在等待重新统计").into()); }
        Some(if !r.retryable || r.failures>=MAX_AUTOMATIC_FAILURES {
            fm_settings::localization::tr("已保留上次结果，请手动重试").into()
        } else {
            let secs = COOLDOWN.saturating_sub(r.at.elapsed()).as_secs();
            fm_settings::localization::format("约 {secs} 秒后自动重试，也可立即手动重试", &[("secs", secs.to_string())])
        })
    }

    pub fn reset_terminal_backoff(&mut self,session:u64){
        self.terminal_overflow.remove(&session);
        for ((owner,k),r) in &mut self.terminal_history{if *owner==session{r.retry_reset=true;self.reusable.remove(k);}}
        if let Some(s)=self.states.get_mut(&session){
            for (k,(_,_,m)) in &s.completed{if matches!(m.status,Status::Failed(_)|Status::Partial){self.reusable.remove(k);}}
            s.completed.retain(|_,(_,_,m)|!matches!(m.status,Status::Failed(_)|Status::Partial));
        }
    }
    pub(super) fn reset_terminal_target(&mut self,session:u64,file:&LocatedFile){
        if let Some(r)=self.terminal_history.get_mut(&(session,key(file))){r.retry_reset=true;self.reusable.remove(&key(file));}
    }
    pub(super) fn terminal_observed(history:&mut BTreeMap<(u64,(u64,u64,String)),TerminalRecord>,overflow:&mut BTreeMap<u64,fm_contracts::Ticket>,automatic:bool,binding:Binding,root:&LocatedFile,value:&Measurement){
        let k=(binding.ticket.session,key(&value.directory));
        if !matches!(value.status,Status::Partial|Status::Failed(_)){if value.status==Status::Complete{history.remove(&k);}return;}
        let count=history.get(&k).filter(|r|r.binding.ticket==binding.ticket&&r.root==*root&&!r.retry_reset).map_or(1,|r|r.failures.saturating_add(1));
        if history.len()>=CACHE_LIMIT&&!history.contains_key(&k){
            // Only prior-cycle reset history may be evicted, never current retry counters.
            if let Some(old)=history.iter().filter(|(_,r)|r.retry_reset).min_by_key(|(_,r)|r.at).map(|(k,_)|k.clone()){history.remove(&old);}
            else {if automatic{overflow.insert(binding.ticket.session,binding.ticket);}return;}
        }
        history.insert(k,TerminalRecord{binding,root:root.clone(),value:value.clone(),at:Instant::now(),failures:count,due:false,retryable:retryable(value),retry_reset:false});
    }
    pub fn automatic_terminal_suppressed(&mut self,b:Binding,root:&LocatedFile,target:&LocatedFile)->bool{
        let k=(b.ticket.session,key(target));
        let Some(r)=self.terminal_history.get(&k).filter(|r|r.binding.ticket==b.ticket&&r.root==*root&&r.value.directory==*target)else{return false;};
        let eligible=r.retry_reset||(r.retryable&&r.failures<MAX_AUTOMATIC_FAILURES&&r.at.elapsed()>=COOLDOWN);
        if !eligible{return true;}
        if let Some(s)=self.states.get_mut(&b.ticket.session).filter(|s|s.binding==b){
            if s.completed.get(&key(target)).is_some_and(|(_,_,m)|m.status!=Status::Complete){s.completed.remove(&key(target));s.continuity.remove(&key(target));self.reusable.remove(&key(target));}
        }
        false
    }
    pub(super) fn terminal_display(&self,b:Binding,file:&LocatedFile)->Option<&Measurement>{
        self.terminal_history.get(&(b.ticket.session,key(file))).filter(|r|r.binding.ticket==b.ticket&&r.binding.revision<=b.revision&&r.value.directory==*file).map(|r|&r.value)
    }
    pub(super) fn terminal_expiry(&self,b:Binding,now:Instant)->Option<Duration>{
        self.terminal_history.values().filter(|r|r.binding.ticket==b.ticket&&r.retryable&&r.failures<MAX_AUTOMATIC_FAILURES&&!r.due&&!r.retry_reset).map(|r|COOLDOWN.saturating_sub(now.saturating_duration_since(r.at))).min()
    }
    pub(super) fn expire_terminals(&mut self,b:Binding,now:Instant)->bool{
        let mut any=false;
        for r in self.terminal_history.values_mut().filter(|r|r.binding.ticket==b.ticket&&r.retryable&&r.failures<MAX_AUTOMATIC_FAILURES&&!r.due&&!r.retry_reset){if now.saturating_duration_since(r.at)>=COOLDOWN{r.due=true;any=true;}}
        any
    }
}
#[cfg(test)]mod tests{
 use super::*;
 fn partial(stage:Stage)->Measurement{Measurement{directory:LocatedFile{id:fm_contracts::FileId{volume:7,object:2},path:std::path::PathBuf::from("C:/owned/target")},bytes:3,files:1,directories:1,skipped_links:0,issues:1,problems:vec![Failure::product(stage,None,"fixture")],status:Status::Partial}}
 #[test]fn same_budget_failure_is_not_periodic_retry(){for s in [Stage::TimeBudget,Stage::EntryBudget,Stage::DepthBudget,Stage::ByteOverflow]{assert!(!retryable(&partial(s)));}}
 #[test]fn transient_response_can_cooldown_but_unsupported_cannot(){assert!(retryable(&partial(Stage::Response)));let mut m=partial(Stage::Enumerate);m.problems[0]=Failure::native(Stage::Enumerate,None,std::io::Error::from_raw_os_error(50));assert!(!retryable(&m));}
 #[test]fn sibling_epochs_do_not_reset_attempt_budget(){
  let mut c=Controller::default();let root=LocatedFile{id:fm_contracts::FileId{volume:7,object:1},path:std::path::PathBuf::from("C:/owned")};let m=partial(Stage::Response);let mut b=Binding{ticket:fm_contracts::Ticket{session:851,lane:fm_contracts::Lane::Directory,generation:1},revision:1};
  for attempt in 1..=3{Controller::terminal_observed(&mut c.terminal_history,&mut c.terminal_overflow,true,b,&root,&m);for _ in 0..100{b.revision+=1;assert!(c.automatic_terminal_suppressed(b,&root,&m.directory));}let r=c.terminal_history.values_mut().next().unwrap();r.at=Instant::now()-Duration::from_secs(61);assert_eq!(r.failures,attempt);assert_eq!(c.automatic_terminal_suppressed(b,&root,&m.directory),attempt>=3);}
  c.reset_terminal_backoff(851);assert!(!c.automatic_terminal_suppressed(b,&root,&m.directory));
 }
 #[test]fn failed_history_overflow_pauses_auto_without_evicting_or_limiting_successes(){
  let mut c=Controller::default();let root=LocatedFile{id:fm_contracts::FileId{volume:7,object:1},path:std::path::PathBuf::from("C:/owned")};let b=Binding{ticket:fm_contracts::Ticket{session:852,lane:fm_contracts::Lane::Directory,generation:1},revision:1};let mut m=partial(Stage::Response);
  for n in 0..CACHE_LIMIT{m.directory.id.object=(n+2) as u64;m.directory.path=root.path.join(format!("owned-{n}"));Controller::terminal_observed(&mut c.terminal_history,&mut c.terminal_overflow,true,b,&root,&m);}
  assert_eq!(c.terminal_history.len(),CACHE_LIMIT);assert!(!c.terminal_overflow_paused(b));let old=c.terminal_history.keys().next().unwrap().clone();
  m.directory.id.object=999999;m.directory.path=root.path.join("overflow");Controller::terminal_observed(&mut c.terminal_history,&mut c.terminal_overflow,true,b,&root,&m);
  assert!(c.terminal_overflow_paused(b));assert!(c.terminal_history.contains_key(&old));assert_eq!(c.terminal_history.len(),CACHE_LIMIT);
  // A successful explicit request is still accepted by the history recorder; no failure-limit rejection.
  m.status=Status::Complete;Controller::terminal_observed(&mut c.terminal_history,&mut c.terminal_overflow,false,b,&root,&m);
  c.reset_terminal_backoff(852);assert!(!c.terminal_overflow_paused(b));assert_eq!(c.terminal_history.len(),CACHE_LIMIT);assert!(c.terminal_history.values().all(|r|r.retry_reset));
 }


 #[test]fn explicit_retry_reset_preserves_partial_display_without_exact_sort(){
  let mut c=Controller::default();let root=LocatedFile{id:fm_contracts::FileId{volume:7,object:1},path:"C:/owned".into()};let b=Binding{ticket:fm_contracts::Ticket{session:853,lane:fm_contracts::Lane::Directory,generation:1},revision:1};let m=partial(Stage::Response);c.synchronize(b).unwrap();Controller::terminal_observed(&mut c.terminal_history,&mut c.terminal_overflow,false,b,&root,&m);store(c.states.get_mut(&853).unwrap(),1,m.clone());
  c.reset_terminal_backoff(853);let n=Binding{revision:2,..b};c.synchronize(n).unwrap();let shown=c.display_measurement(n,&m.directory).unwrap();assert_eq!(shown.0.bytes,3);assert_eq!(shown.0.status,Status::Partial);assert!(shown.1);assert!(c.ordering_values(n,&root).is_empty());assert!(!c.automatic_terminal_suppressed(n,&root,&m.directory));
  c.reset_terminal_target(853,&m.directory);assert!(c.display_measurement(n,&m.directory).is_some());Controller::terminal_observed(&mut c.terminal_history,&mut c.terminal_overflow,true,n,&root,&m);assert_eq!(c.terminal_history.values().next().unwrap().failures,1);assert!(c.automatic_terminal_suppressed(n,&root,&m.directory));
  let mut newer=m.clone();newer.bytes=5;Controller::terminal_observed(&mut c.terminal_history,&mut c.terminal_overflow,true,n,&root,&newer);assert_eq!(c.display_measurement(n,&m.directory).unwrap().0.bytes,5);
  newer.status=Status::Complete;newer.bytes=19;Controller::terminal_observed(&mut c.terminal_history,&mut c.terminal_overflow,false,n,&root,&newer);store(c.states.get_mut(&853).unwrap(),3,newer);assert_eq!(c.display_measurement(n,&m.directory).unwrap().0.bytes,19);assert!(c.terminal_history.is_empty());
 }
}
