// Appended inside the exact production Catalog module. Only Backend is inert.
pub struct Spy{pub scans:AtomicUsize,pub verifies:AtomicUsize,pub inspections:AtomicUsize}
pub fn file(object:u64)->LocatedFile{LocatedFile{id:fm_contracts::FileId{volume:1,object},path:PathBuf::from(format!(r"C:\inert\folder{object}"))}}
impl Backend for Spy{
 fn scan(&self,cancel:&Cancel)->(platform::Snapshot,Vec<String>){
  self.scans.fetch_add(1,Ordering::SeqCst);
  (platform::Snapshot{roots:vec![platform::Root{id:"cloud:OneDrive",label:"inert".into(),directory:file(1)}],cancelled:cancel.is_cancelled(),..Default::default()},vec![])
 }
 fn verify(&self,root:&platform::Root,_:&Cancel)->Result<LocatedFile,String>{self.verifies.fetch_add(1,Ordering::SeqCst);Ok(root.directory.clone())}
 fn inspect(&self,_:&std::path::Path,_:&Cancel)->Result<LocatedFile,String>{self.inspections.fetch_add(1,Ordering::SeqCst);Ok(file(3))}
}
pub fn fixture()->(Catalog,Arc<Spy>){
 let spy=Arc::new(Spy{scans:AtomicUsize::new(0),verifies:AtomicUsize::new(0),inspections:AtomicUsize::new(0)});
 (Catalog::with_backend(spy.clone(),Arc::new(Gate{active:AtomicUsize::new(0),limit:1})),spy)
}
pub fn state(c:&Catalog)->(usize,u64,bool){(c.configured.len(),c.epoch,c.busy())}
