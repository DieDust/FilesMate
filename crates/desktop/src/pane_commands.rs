//! Shared capture dispatch and default-off pane ownership, not an IPC protocol.
//! Registry polling belongs to the desktop supervisor, including after a tab or
//! window drops its ID. Closed means logical panel/completion drain, NOT native
//! read-handle release. Dropping the registry is emergency abandonment.
use fm_application::{DirectoryClient,DirectoryCommand};
use fm_contracts::Ticket;

#[derive(Clone)]
pub(crate) enum CapturePort {
    Legacy(DirectoryClient),
    Refused(String),
    #[cfg(feature="experimental-compact-index")]
    Scoped(scoped::CaptureBinding),
}
impl CapturePort {
    pub(crate) fn legacy(client:DirectoryClient)->Self{Self::Legacy(client)}
    pub(crate) fn refused(reason:String)->Self{Self::Refused(reason)}
    /// A synchronous Err means this adapter did not submit the command. An Ok
    /// still requires the original dedicated reply; it is NOT capture success.
    pub(crate) fn send(&self,command:DirectoryCommand)->Result<(),String>{
        if !matches!(&command,DirectoryCommand::Capture{..}|DirectoryCommand::CaptureSelection{..}|DirectoryCommand::CaptureMemory{..}){return Err("capture port accepts only capture commands".into())}
        match self {
            // Exact original sender for the three supported capture commands.
            Self::Legacy(client)=>client.send(command),
            Self::Refused(reason)=>Err(reason.clone()),
            #[cfg(feature="experimental-compact-index")]
            Self::Scoped(binding)=>binding.send(command),
        }
    }
}
#[cfg(feature="experimental-compact-index")]
mod scoped {
    use super::*;
    use fm_application::{compact_desktop_owner::Handle,compact_pane::{Pane,Intent,Event}};
    use std::{collections::BTreeMap,sync::{Arc,Mutex,Weak,TryLockError,atomic::{AtomicU64,AtomicBool,Ordering}}};
    const ACTIVE:usize=32;
    static NEXT_PANE:AtomicU64=AtomicU64::new(0);
    #[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
    pub(crate) struct PaneId(u64);
    #[derive(Clone,Debug,PartialEq,Eq)]
    pub(crate) enum RegistryError{Full,IdentityExhausted,Missing,Busy,Poisoned,Stopped,NotReady,StaleCapture,UnsupportedCapture,Application(String)}
    impl std::fmt::Display for RegistryError{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{write!(f,"pane registry: {self:?}")}}
    fn allocate(next:&AtomicU64,active:usize)->Result<PaneId,RegistryError>{
        if active>=ACTIVE{return Err(RegistryError::Full)}
        next.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|n|n.checked_add(1)).map(|n|PaneId(n+1)).map_err(|_|RegistryError::IdentityExhausted)
    }
    fn capture_ticket(command:&DirectoryCommand)->Result<Ticket,RegistryError>{match command{
        DirectoryCommand::Capture{ticket,..}|DirectoryCommand::CaptureSelection{ticket,..}|DirectoryCommand::CaptureMemory{ticket,..}=>Ok(*ticket),
        _=>Err(RegistryError::UnsupportedCapture),
    }}
    fn verify(expected:Ticket,epoch:u64,ticket:Ticket,current:Option<Ticket>,current_epoch:Option<u64>)->Result<(),RegistryError>{
        if ticket!=expected||current!=Some(expected)||current_epoch!=Some(epoch){Err(RegistryError::StaleCapture)}else{Ok(())}
    }
    #[derive(Clone)]
    pub(crate) struct CaptureBinding{pane:Weak<Mutex<Pane>>,faulted:Arc<AtomicBool>,ticket:Ticket,epoch:u64}
    impl CaptureBinding {
        pub(super) fn send(&self,command:DirectoryCommand)->Result<(),String>{
            if self.faulted.load(Ordering::Acquire){return Err(RegistryError::Stopped.to_string())}
            let ticket=capture_ticket(&command).map_err(|e|e.to_string())?;
            let pane=self.pane.upgrade().ok_or_else(||RegistryError::Missing.to_string())?;
            let mut p=pane.try_lock().map_err(|e|match e{TryLockError::WouldBlock=>RegistryError::Busy,TryLockError::Poisoned(_)=>{self.faulted.store(true,Ordering::Release);RegistryError::Poisoned}}.to_string())?;
            verify(self.ticket,self.epoch,ticket,p.current().map(|i|i.ticket),p.route_epoch()).map_err(|e|e.to_string())?;
            p.send(command).map_err(|e|e.to_string())
        }
    }
    pub(crate) struct PaneOutput{pub pane:PaneId,pub event:Result<Event,RegistryError>}
    pub(crate) struct PaneRegistry{panes:BTreeMap<PaneId,Arc<Mutex<Pane>>>,faulted:Arc<AtomicBool>}
    impl PaneRegistry {
        pub(crate) fn new()->Self{Self{panes:BTreeMap::new(),faulted:Arc::new(AtomicBool::new(false))}}
        pub(crate) fn len(&self)->usize{self.panes.len()}
        pub(crate) fn is_empty(&self)->bool{self.panes.is_empty()}
        /// Only a Ready supervisor Handle is useful; navigate preserves the real
        /// supervisor's NotReady/Unsupported errors. No Store is created here.
        pub(crate) fn create(&mut self,handle:Handle)->Result<PaneId,RegistryError>{
            self.admit()?;let id=allocate(&NEXT_PANE,self.panes.len())?;
            self.panes.insert(id,Arc::new(Mutex::new(Pane::new(handle))));Ok(id)
        }
        fn admit(&self)->Result<(),RegistryError>{if self.faulted.load(Ordering::Acquire){Err(RegistryError::Stopped)}else{Ok(())}}
        fn with<R>(&self,id:PaneId,f:impl FnOnce(&mut Pane)->Result<R,RegistryError>)->Result<R,RegistryError>{
            let pane=self.panes.get(&id).ok_or(RegistryError::Missing)?;
            let mut p=pane.try_lock().map_err(|e|match e{TryLockError::WouldBlock=>RegistryError::Busy,TryLockError::Poisoned(_)=>{self.faulted.store(true,Ordering::Release);RegistryError::Poisoned}})?;
            f(&mut p)
        }
        /// Ok only stages navigation. Commit UI options/history on Event::Committed.
        pub(crate) fn navigate(&self,id:PaneId,intent:Intent)->Result<(),RegistryError>{self.admit()?;self.with(id,|p|p.navigate(intent).map_err(|e|RegistryError::Application(e.to_string())))}
        pub(crate) fn send(&self,id:PaneId,command:DirectoryCommand)->Result<(),RegistryError>{self.admit()?;self.with(id,|p|p.send(command).map_err(|e|RegistryError::Application(e.to_string())))}
        pub(crate) fn capture_port(&self,id:PaneId)->Result<CapturePort,RegistryError>{
            self.admit()?;let weak=Arc::downgrade(self.panes.get(&id).ok_or(RegistryError::Missing)?);
            self.with(id,|p|{let ticket=p.current().ok_or(RegistryError::NotReady)?.ticket;let epoch=p.route_epoch().ok_or(RegistryError::NotReady)?;
                Ok(CapturePort::Scoped(CaptureBinding{pane:weak,faulted:self.faulted.clone(),ticket,epoch}))})
        }
        pub(crate) fn begin_close(&self,id:PaneId)->Result<(),RegistryError>{self.with(id,|p|{p.begin_close();Ok(())})}
        /// Busy/poisoned entries stay owned and are reported; caller must keep
        /// polling/retry or choose explicit emergency exit, never assume closure.
        pub(crate) fn begin_close_all(&self)->Vec<(PaneId,RegistryError)>{self.panes.keys().filter_map(|id|self.begin_close(*id).err().map(|e|(*id,e))).collect()}
        /// One bounded Pane::poll per active entry. No extra I/O, channels, worker
        /// threads or joins under this lock. Completion route provenance is kept
        /// inside Event unchanged; the outer ID prevents cross-pane dispatch.
        pub(crate) fn poll(&mut self)->Vec<PaneOutput>{
            let mut out=Vec::new();let mut closed=Vec::new();
            for (&id,pane) in &self.panes {
                match pane.try_lock(){
                    Ok(mut p)=>{for event in p.poll(){if matches!(&event,Event::Closed){closed.push(id)}out.push(PaneOutput{pane:id,event:Ok(event)});}},
                    Err(TryLockError::WouldBlock)=>out.push(PaneOutput{pane:id,event:Err(RegistryError::Busy)}),
                    Err(TryLockError::Poisoned(_))=>{self.faulted.store(true,Ordering::Release);out.push(PaneOutput{pane:id,event:Err(RegistryError::Poisoned)});},
                }
            }
            for id in closed{self.panes.remove(&id);}out
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use fm_contracts::Lane;
        fn ticket(generation:u64)->Ticket{Ticket{session:4,lane:Lane::Directory,generation}}
        #[test] fn pane_identity_is_checked_monotonic_and_limit_is_active_not_history(){
            let next=AtomicU64::new(0);let mut previous=None;
            for _ in 0..1000{let id=allocate(&next,0).unwrap();if let Some(p)=previous{assert!(id>p)}previous=Some(id)}
            let before=next.load(Ordering::Relaxed);assert_eq!(allocate(&next,32),Err(RegistryError::Full));assert_eq!(next.load(Ordering::Relaxed),before);assert!(allocate(&next,31).is_ok());
            let max=AtomicU64::new(u64::MAX);assert_eq!(allocate(&max,0),Err(RegistryError::IdentityExhausted));assert_eq!(max.load(Ordering::Relaxed),u64::MAX);
        }
        #[test] fn capture_binding_checks_route_epoch_even_if_full_ticket_reused(){
            let t=ticket(1);assert_eq!(verify(t,8,t,Some(t),Some(8)),Ok(()));
            for (sent,current,epoch) in [(ticket(2),Some(t),Some(8)),(t,Some(ticket(2)),Some(8)),(t,Some(t),Some(9)),(t,None,None)]{assert_eq!(verify(t,8,sent,current,epoch),Err(RegistryError::StaleCapture));}
        }
        #[test] fn missing_weak_capture_refuses_before_submission_and_registry_fault_latches(){
            let t=ticket(1);let faulted=Arc::new(AtomicBool::new(false));
            let binding=CaptureBinding{pane:Weak::new(),faulted:faulted.clone(),ticket:t,epoch:1};
            let(tx,rx)=std::sync::mpsc::sync_channel(1);
            assert_eq!(binding.send(DirectoryCommand::Capture{ticket:t,revision:1,request:1,one:None,reply:tx}),Err(RegistryError::Missing.to_string()));
            assert!(matches!(rx.try_recv(),Err(std::sync::mpsc::TryRecvError::Disconnected)));
            let registry=PaneRegistry{panes:BTreeMap::new(),faulted};assert_eq!(registry.admit(),Ok(()));registry.faulted.store(true,Ordering::Release);assert_eq!(registry.admit(),Err(RegistryError::Stopped));
        }
        #[test] fn capture_port_whitelist_does_not_allow_navigation_or_selection(){
            let t=ticket(1);assert_eq!(capture_ticket(&DirectoryCommand::Page{ticket:t,revision:1,start:0}),Err(RegistryError::UnsupportedCapture));
            let(tx,_rx)=std::sync::mpsc::sync_channel(1);assert_eq!(capture_ticket(&DirectoryCommand::Capture{ticket:t,revision:1,request:1,one:None,reply:tx}),Ok(t));
        }
    }
}
#[cfg(feature="experimental-compact-index")]
pub(crate) use scoped::{PaneId,PaneOutput,PaneRegistry,RegistryError};
