//! Typed completion travels in the same bounded FIFO as every accepted batch.
//! Only this real-scanner adapter constructs Exhausted; ordinary End is not proof.
//! Zero read issues is a valid exhausted scan; runtime continuity decides whether
//! that scan is clean or carries a separate ordinary-change diagnostic.
use super::*;
#[cfg(test)] use std::sync::Mutex;
struct Binding { root: LocatedFile, epoch: i64, cancel: Cancel, exclusions:Arc<exclusions::Compiled> }
pub(super) struct Exhausted { binding: Arc<Binding>, issues: usize, diagnostics:crate::scan_diagnostics::Summary }
impl Exhausted{pub(super) fn diagnostics(&self)->crate::scan_diagnostics::Summary{self.diagnostics}}
pub(super) struct Receipt { binding: Arc<Binding>, issued: bool, consumed: bool }
pub(super) struct Producer(Arc<Binding>);
impl Receipt {
    pub(super) fn new(root: LocatedFile, epoch: i64, cancel: Cancel, exclusions:Arc<exclusions::Compiled>) -> Self {
        Self { binding:Arc::new(Binding { root, epoch, cancel, exclusions }), issued:false, consumed:false }
    }
    pub(super) fn producer(&mut self) -> Option<Producer> {
        if self.issued { return None; } self.issued=true; Some(Producer(self.binding.clone()))
    }
    pub(super) fn take(&mut self, proof: Exhausted, root: &LocatedFile, epoch: i64, issues: usize) -> bool {
        if self.consumed || !self.issued || !Arc::ptr_eq(&proof.binding,&self.binding)
            || self.binding.cancel.is_cancelled() || root != &self.binding.root || epoch != self.binding.epoch
            || proof.issues != issues { return false; }
        self.consumed=true; true
    }
}
impl Producer {
    pub(super) fn scan(self, root: LocatedFile, epoch: i64, tx: SyncSender<Scan>, cache: PathBuf,
        cancel: Cancel, scope: ReadScope) {
        if root != self.0.root || epoch != self.0.epoch || scope.volume_allowed() || scope.inspect_only() || self.0.cancel.is_cancelled() {
            let _ = tx.send(Scan::End { root: root.path, epoch, state: LoadState::Cancelled, issues: 0 }); return;
        }
        let end_tx=tx.clone(); let end_root=root.path.clone();
        scan_inner(root, epoch, None, tx, cache, cancel.clone(), self.0.exclusions.clone(), scope, &mut |issues,diagnostics| {
            if cancel.is_cancelled() || self.0.cancel.is_cancelled() { return false; }
            let proof=Exhausted { binding:self.0.clone(), issues, diagnostics };
            // No side channel: a rejected/disconnected send drops the proof.
            let _=end_tx.send(Scan::ObservedEnd { root:end_root.clone(), epoch, issues, proof });
            true
        });
    }
}
#[cfg(test)]
static DENIED_CHILDREN: std::sync::OnceLock<Mutex<Vec<(PathBuf,PathBuf)>>> = std::sync::OnceLock::new();
#[cfg(test)]
pub(super) fn test_deny_child(root: &Path, child: &Path) -> bool {
    DENIED_CHILDREN.get_or_init(Default::default).lock().unwrap().iter().any(|(r,c)| r==root && c==child)
}
#[cfg(test)]
pub(super) struct DeniedChild(PathBuf,PathBuf);
#[cfg(test)]
impl DeniedChild {
    pub(super) fn new(root: &Path, child: &Path) -> Self {
        assert!(child.starts_with(root) && child != root);
        DENIED_CHILDREN.get_or_init(Default::default).lock().unwrap().push((root.into(),child.into()));
        Self(root.into(),child.into())
    }
}
#[cfg(test)]
impl Drop for DeniedChild {
    fn drop(&mut self) { DENIED_CHILDREN.get().unwrap().lock().unwrap().retain(|p|p!=&(self.0.clone(),self.1.clone())); }
}

#[cfg(test)]
static EXTRA_FAULTS: std::sync::OnceLock<std::sync::Mutex<Vec<(PathBuf,PathBuf,u8)>>> = std::sync::OnceLock::new();
#[cfg(test)]
pub(super) fn test_fault(root:&Path,path:&Path,kind:u8)->bool{
    EXTRA_FAULTS.get_or_init(Default::default).lock().unwrap().iter().any(|(r,p,k)|r==root&&p==path&&*k==kind)
}
#[cfg(test)]
pub(super) struct Fault(PathBuf,PathBuf,u8);
#[cfg(test)]
impl Fault{
    pub(super) fn new(root:&Path,path:&Path,kind:u8)->Self{
        assert!(path.starts_with(root));assert!(kind==1||kind==2);
        EXTRA_FAULTS.get_or_init(Default::default).lock().unwrap().push((root.into(),path.into(),kind));Self(root.into(),path.into(),kind)
    }
}
#[cfg(test)]
impl Drop for Fault{fn drop(&mut self){EXTRA_FAULTS.get().unwrap().lock().unwrap().retain(|p|p!=&(self.0.clone(),self.1.clone(),self.2));}}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(label:&str)->(PathBuf,LocatedFile,Arc<exclusions::Compiled>){
        static NEXT:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
        let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));
        let base=parent.join(format!("r16-proof-{label}-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
        std::fs::create_dir(&base).unwrap();let path=base.join("source");std::fs::create_dir(&path).unwrap();
        let root=fm_platform_windows::locate(&path).unwrap();(base,root,Arc::new(exclusions::Compiled::new(Default::default()).unwrap()))
    }
    #[test]
    fn ordinary_proof_single_producer_and_foreign_same_root_epoch_refused(){
        let(base,root,exclusions)=fixture("foreign");let child=root.path.join("blocked");std::fs::create_dir(&child).unwrap();let _deny=DeniedChild::new(&root.path,&child);
        let cancel=Cancel::default();let mut first=Receipt::new(root.clone(),17,cancel.clone(),exclusions.clone());
        let producer=first.producer().unwrap();assert!(first.producer().is_none());
        let scope=ReadScope::private(vec![root.path.clone()]).unwrap();let(tx,rx)=std::sync::mpsc::sync_channel(8);let scan_root=root.clone();
        std::thread::spawn(move||producer.scan(scan_root,17,tx,base.join("cache"),cancel,scope)).join().unwrap();
        let proof=rx.into_iter().find_map(|e|match e{Scan::ObservedEnd{proof,issues:1,..}=>Some(proof),_=>None}).expect("real exhausted proof");
        assert!(proof.diagnostics().describe().contains("permission=1"));
        assert!(proof.diagnostics().describe().contains("Directory/Permission"));
        let mut foreign=Receipt::new(root.clone(),17,Cancel::default(),exclusions);let _=foreign.producer().unwrap();
        assert!(!foreign.take(proof,&root,17,1));
    }
    #[test]
    fn ordinary_producer_zero_capacity_fifo_cancel_disconnect_joins(){
        let(base,root,exclusions)=fixture("disconnect");std::fs::write(root.path.join("a.txt"),b"a").unwrap();
        let cancel=Cancel::default();let mut receipt=Receipt::new(root.clone(),18,cancel.clone(),exclusions);let producer=receipt.producer().unwrap();
        let scope=ReadScope::private(vec![root.path.clone()]).unwrap();let(tx,rx)=std::sync::mpsc::sync_channel(0);let child_cancel=cancel.clone();
        let worker=std::thread::spawn(move||producer.scan(root,18,tx,base.join("cache"),child_cancel,scope));
        assert!(matches!(rx.recv_timeout(Duration::from_secs(10)).unwrap(),Scan::Backend{..}));
        cancel.cancel();drop(rx);worker.join().unwrap();assert!(!receipt.consumed);
        // Real scanner/synchronous FIFO, no queued proof can survive receiver drop.
    }
}
