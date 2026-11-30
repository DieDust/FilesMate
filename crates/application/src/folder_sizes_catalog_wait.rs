use super::*;
#[derive(Clone)]
pub(super) struct CatalogWait{pub id:u64,pub started:Instant,pub rejected:bool}
impl Controller {
    // Observed binding is presentation/pending ownership only, not authorization.
    pub fn hold_automatic_revision(&mut self,next:Binding,root:&LocatedFile)->bool {
        let Some(s)=self.states.get_mut(&next.ticket.session)else{return false;};
        let Some(p)=s.pending.as_mut()else{return false;};
        if !p.automatic || p.directories.len()!=1 || next.ticket!=s.binding.ticket
            || next.revision<s.binding.revision || p.manual_root.as_ref()!=Some(root)
            || (next.revision==s.binding.revision && !self.catalog_wait.contains_key(&next.ticket.session))
            {return false;}
        let proof_missing=p.proofs.as_ref().is_none_or(|v|v.get(&p.directories[0]).is_none());
        let already_waiting=self.catalog_wait.get(&next.ticket.session).is_some_and(|v|v.id==p.id);
        if proof_missing && !p.cancel.is_cancelled() && !already_waiting{return false;}
        if proof_missing && already_waiting{p.cancel.cancel();if let Some(v)=self.catalog_wait.get_mut(&next.ticket.session){v.rejected=true;}}
        self.catalog_wait.entry(next.ticket.session).and_modify(|v|{if v.id!=p.id{*v=CatalogWait{id:p.id,started:Instant::now(),rejected:false};}})
            .or_insert(CatalogWait{id:p.id,started:Instant::now(),rejected:false});
        s.completed.retain(|k,(_,at,m)|m.status==Status::Complete&&at.elapsed()<RESULT_TTL&&s.continuity.get(k).is_some_and(CacheProof::valid));
        s.continuity.retain(|k,_|s.completed.contains_key(k));
        s.binding=next;true
    }
    pub fn catalog_validation_request(&self,b:Binding)->Option<(Binding,u64,LocatedFile,LocatedFile)> {
        let s=self.states.get(&b.ticket.session).filter(|s|s.binding==b)?;let p=s.pending.as_ref()?;
        self.catalog_wait.get(&b.ticket.session).filter(|v|v.id==p.id&&!v.rejected)?;
        Some((p.binding,p.id,p.manual_root.clone()?,p.directories.first()?.clone()))
    }
    pub fn accept_catalog_validation(&mut self,b:Binding,receipt:&fm_directory::service::FolderSizePendingReceipt)->bool {
        let Some(s)=self.states.get_mut(&b.ticket.session).filter(|s|s.binding==b)else{return false;};
        let Some(p)=s.pending.as_mut()else{return false;};
        if let Some(wait)=self.catalog_wait.get_mut(&b.ticket.session).filter(|v|v.id==p.id){
            if wait.started.elapsed()>Duration::from_secs(2){wait.rejected=true;p.cancel.cancel();return false;}
        }
        let Some(root)=p.manual_root.as_ref()else{return false;};
        if p.directories.len()!=1 || !self.catalog_wait.get(&b.ticket.session).is_some_and(|v|v.id==p.id&&!v.rejected)
            || !receipt.matches(p.binding,b,p.id,root,&p.directories[0])
            || p.proofs.as_ref().is_none_or(|v|v.get(&p.directories[0]).is_none()) {return false;}
        p.accepted_binding=b;self.catalog_receipts.insert(b.ticket.session,(p.id,receipt.clone()));self.catalog_wait.remove(&b.ticket.session);true
    }
    pub fn reject_catalog_validation(&mut self,b:Binding,id:u64){
        if let Some(s)=self.states.get_mut(&b.ticket.session).filter(|s|s.binding==b){
            if let Some(p)=s.pending.as_mut().filter(|p|p.id==id){
                if let Some(v)=self.catalog_wait.get_mut(&b.ticket.session).filter(|v|v.id==id){v.rejected=true;p.cancel.cancel();}
            }
        }
    }
    // Track a receiver across observation epochs without claiming accepted results.
    pub fn pending_context_current(&self,old:Binding,now:Binding,id:u64)->bool {
        old.ticket==now.ticket && self.states.get(&now.ticket.session).filter(|s|s.binding==now)
            .and_then(|s|s.pending.as_ref()).is_some_and(|p|p.id==id&&p.binding.ticket==old.ticket)
    }
}


#[cfg(all(test,windows))]
mod tests {
    use super::*;
    fn setup(name:&str)->(Controller,Binding,LocatedFile,LocatedFile){
        let path=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned root required")).join(name);
        std::fs::create_dir(&path).unwrap();std::fs::create_dir(path.join("target")).unwrap();std::fs::write(path.join("target/file"),b"abc").unwrap();
        let root=fm_platform_windows::locate(&path).unwrap();let target=fm_platform_windows::locate(&path.join("target")).unwrap();
        let b=Binding{ticket:fm_contracts::Ticket{session:831,lane:fm_contracts::Lane::Directory,generation:1},revision:1};
        let mut c=Controller::default();c.begin_automatic(b,target.clone(),root.clone(),Limits::default()).unwrap();
        let until=Instant::now()+Duration::from_secs(5);
        while c.states[&831].pending.as_ref().unwrap().proofs.as_ref().unwrap().get(&target).is_none(){assert!(Instant::now()<until);std::thread::sleep(Duration::from_millis(5));}
        (c,b,root,target)
    }
    fn finish(c:&mut Controller,b:Binding){let end=Instant::now()+Duration::from_secs(5);while !c.poll(b).unwrap(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(5));}}
    #[test]
    fn offscreen_wait_preserves_original_receiver_and_never_publishes_without_receipt(){
        let(mut c,b,root,target)=setup("p83-offscreen");let n=Binding{revision:2,..b};let id=c.automatic_request_id(b).unwrap();
        assert!(c.hold_automatic_revision(n,&root));assert_eq!(c.states[&831].pending.as_ref().unwrap().binding,b);assert_eq!(c.states[&831].pending.as_ref().unwrap().accepted_binding,b);
        assert!(!c.poll(n).unwrap());assert!(c.busy(n));assert!(c.ordering_values(n,&root).is_empty());
        c.reject_catalog_validation(n,id);assert!(c.busy(n));assert!(c.cancellation_requested(n));finish(&mut c,n);
        assert!(!c.busy(n));assert_ne!(c.measurement(n,&target).unwrap().status,Status::Complete);assert!(c.ordering_values(n,&root).is_empty());
    }
    #[test]
    fn target_proof_loss_during_wait_and_next_epoch_keeps_cancel_receiver(){
        let(mut c,b,root,target)=setup("p83-proof-loss");let n=Binding{revision:2,..b};assert!(c.hold_automatic_revision(n,&root));
        std::fs::write(target.path.join("file"),b"changed").unwrap();let end=Instant::now()+Duration::from_secs(5);
        while c.states[&831].pending.as_ref().unwrap().proofs.as_ref().unwrap().get(&target).is_some(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(5));}
        let later=Binding{revision:3,..b};assert!(c.hold_automatic_revision(later,&root));assert!(c.busy(later));assert!(c.cancellation_requested(later));
        assert_eq!(c.states[&831].pending.as_ref().unwrap().binding,b);finish(&mut c,later);assert!(!c.busy(later));
        assert_ne!(c.measurement(later,&target).unwrap().status,Status::Complete);
    }
    #[test]
    fn expired_wait_requests_cancel_without_claiming_terminal(){
        let(mut c,b,root,_)=setup("p83-timeout");let n=Binding{revision:2,..b};assert!(c.hold_automatic_revision(n,&root));
        c.catalog_wait.get_mut(&831).unwrap().started=Instant::now()-Duration::from_secs(3);
        // A real worker may already have replied. If it has, poll may finish;
        // otherwise pending/cancel remain. Neither branch invents a response.
        let done=c.poll(n).unwrap();if !done{assert!(c.busy(n));assert!(c.cancellation_requested(n));finish(&mut c,n);}
        assert!(!c.busy(n));assert!(matches!(c.snapshot(n),Some(Snapshot::Ready{..})));
    }
}
