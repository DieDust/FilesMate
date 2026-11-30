//! Trusted-supervisor recovery only. A serialized receipt is authority supplied
//! by that supervisor, never a marker discovered inside an arbitrary directory.
//! This does not claim a private DACL or protection from hostile sidecar writers.
use super::*;
use crate::{capacity_runtime::compact::RecoveryAuthorization,capacity_space::{self as space,Sampler}};
use fm_contracts::LocatedFile;
use serde::{Deserialize,Serialize};
use std::sync::Mutex;

const WAL:&str="compact-r6.sqlite-wal";
const SHM:&str="compact-r6.sqlite-shm";
const JOURNAL:&str="compact-r6.sqlite-journal";

/// Lossless serialization of the real Windows sampler Binding, not a drive-letter
/// guess or the unrelated FileId volume serial. No fake sampler is accepted here.
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct AllocationBinding {volume:String,canonical:PathBuf}
impl From<space::Binding> for AllocationBinding {
    fn from(binding:space::Binding)->Self{Self{volume:binding.volume.0,canonical:binding.canonical}}
}
impl AllocationBinding {
    fn matches(&self,binding:&space::Binding)->bool{
        self.volume==binding.volume.0&&self.canonical==binding.canonical
    }
}
fn allocation_binding(path:&Path)->Result<space::Binding>{
    space::windows::WindowsSampler.bind(path).map_err(|e|admit(format!("actual compact volume binding unavailable: {e:?}")))
}

/// An opaque receipt from a successfully initialized owner. Deserialize only from
/// a trusted supervisor's out-of-band handoff, never from cache/user path content.
/// Sidecar presence is exact: None means absent, Some means that exact file ID.
/// Receipts must be captured at the crash handshake, not reused across cleanup.
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryReceipt {
    format_version:u32,
    parent_binding:ReadBinding,
    parent_chain:Vec<LocatedFile>,
    cache:LocatedFile,
    temp:LocatedFile,
    main:LocatedFile,
    owner:LocatedFile,
    store_identity:[u8;16],
    allocation_binding:AllocationBinding,
    wal:Option<LocatedFile>,
    shm:Option<LocatedFile>,
}
impl RecoveryReceipt {
    /// Identity comparison only; this value grants no recovery authority.
    pub(crate) fn store_identity(&self)->[u8;16]{self.store_identity}

    fn parent(&self)->Result<&LocatedFile>{
        let ReadBinding::Private{version:1,roots}=&self.parent_binding else{
            return Err(admit("recovery requires the original private parent binding"));
        };
        if roots.len()!=1{return Err(admit("recovery requires exactly one original parent"));}
        Ok(&roots[0])
    }
    fn validate_layout(&self)->Result<()>{
        if self.format_version!=6{return Err(admit("unsupported recovery receipt version"));}
        let parent=self.parent()?;
        crate::read_scope::path_shape(&parent.path).map_err(admit)?;
        crate::read_scope::path_shape(&self.cache.path).map_err(admit)?;
        if self.cache.path.parent()!=Some(parent.path.as_path())
            ||self.temp.path!=self.cache.path.join("temp")
            ||self.main.path!=self.cache.path.join(MAIN)
            ||self.owner.path!=self.cache.path.join("owner.lock")
            ||self.wal.as_ref().is_some_and(|file|file.path!=self.cache.path.join(WAL))
            ||self.shm.as_ref().is_some_and(|file|file.path!=self.cache.path.join(SHM)) {
            return Err(admit("recovery receipt layout differs from its owned directory"));
        }
        Ok(())
    }
}

/// These are storage-only scopes. No source-scan or Ordinary authority is added.
struct Pins {
    _parent_scope:ReadScope,
    parent:Arc<ReadLease>,
    scope:ReadScope,
    storage:Arc<ReadLease>,
    _temp_scope:ReadScope,
    temp:Arc<ReadLease>,
    main:Arc<ReadLease>,
    owner:Arc<ReadLease>,
}
fn verify(lease:&ReadLease,file:&LocatedFile,directory:bool)->Result<()>{
    let actual=lease.inspect(&file.path).map_err(admit)?;
    if actual.file!=*file||actual.is_dir!=directory||actual.is_link {
        return Err(admit("recovery pinned object identity/type changed"));
    }
    Ok(())
}
fn absent(path:&Path)->Result<()>{
    match fs::symlink_metadata(path){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(()),
        Err(e)=>Err(admit(e)),
        Ok(_)=>Err(admit(format!("recovery requires absent object: {}",path.display()))),
    }
}
impl Pins {
    fn validate_base(&self,receipt:&RecoveryReceipt)->Result<()>{
        receipt.validate_layout()?;
        verify(&self.parent,receipt.parent()?,true)?;
        if self.parent.compact_chain().map_err(admit)?!=receipt.parent_chain {
            return Err(admit("recovery full parent name/identity chain changed"));
        }
        verify(&self.storage,&receipt.cache,true)?;
        verify(&self.temp,&receipt.temp,true)?;
        verify(&self.main,&receipt.main,false)?;
        verify(&self.owner,&receipt.owner,false)?;
        absent(&receipt.cache.path.join(JOURNAL))?;
        if !receipt.allocation_binding.matches(&allocation_binding(&receipt.main.path)?) {
            return Err(admit("recovery actual allocation volume/path binding changed"));
        }
        let head=self.main.compact_read_header().map_err(admit)?;
        if &head[..16]!=b"SQLite format 3\0"
            ||u32::from_be_bytes(head[60..64].try_into().unwrap())!=6
            ||u32::from_be_bytes(head[68..72].try_into().unwrap())!=1179472723 {
            return Err(admit("recovery refuses foreign/incomplete format-6 header"));
        }
        Ok(())
    }
    fn probe(&self,name:&str,path:&Path)->Result<Option<(LocatedFile,ReadLease)>>{
        match fs::symlink_metadata(path){
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),
            Err(e)=>Err(admit(e)),
            Ok(_)=>{
                let lease=self.scope.compact_file_lease(name).map_err(admit)?;
                let entry=lease.inspect(path).map_err(admit)?;
                if entry.is_dir||entry.is_link{return Err(admit("recovery sidecar is not an ordinary file"));}
                Ok(Some((entry.file,lease)))
            },
        }
    }
}

/// Cloneable, metadata-only crash-handshake capture. Retains the original name
/// chain and exclusive owner lock even if the Store itself is dropped. Drop all
/// captures before clean recovery in the same process. Capturing never invokes
/// SQLite, acquires its gate, checkpoints, or infers a transaction's outcome.
#[derive(Clone)]
pub struct ReceiptCapture {template:RecoveryReceipt,pins:Arc<Pins>}
impl ReceiptCapture {
    pub fn capture(&self)->Result<RecoveryReceipt>{
        self.pins.validate_base(&self.template)?;
        let wal=self.pins.probe(WAL,&self.template.cache.path.join(WAL))?;
        let shm=self.pins.probe(SHM,&self.template.cache.path.join(SHM))?;
        let mut receipt=self.template.clone();
        receipt.wal=wal.as_ref().map(|(file,_)|file.clone());
        receipt.shm=shm.as_ref().map(|(file,_)|file.clone());
        let sides=SidecarPins{wal:wal.map(|(_,pin)|pin),shm:shm.map(|(_,pin)|pin)};
        // Keep both sidecar pins until all exact-presence/ID comparisons finish.
        sides.verify_exact(&receipt)?;
        self.pins.validate_base(&receipt)?;
        Ok(receipt)
    }
}
struct SidecarPins {wal:Option<ReadLease>,shm:Option<ReadLease>}
impl SidecarPins {
    fn from_receipt(pins:&Pins,receipt:&RecoveryReceipt)->Result<Self>{
        let pin=|name:&str,expected:&Option<LocatedFile>|->Result<Option<ReadLease>>{
            if let Some(file)=expected {
                let lease=pins.scope.compact_file_lease(name).map_err(admit)?;
                verify(&lease,file,false)?;Ok(Some(lease))
            }else{absent(&receipt.cache.path.join(name))?;Ok(None)}
        };
        let sides=Self{wal:pin(WAL,&receipt.wal)?,shm:pin(SHM,&receipt.shm)?};
        sides.verify_exact(receipt)?;Ok(sides)
    }
    fn verify_exact(&self,receipt:&RecoveryReceipt)->Result<()>{
        for (name,lease,expected) in [(WAL,&self.wal,&receipt.wal),(SHM,&self.shm,&receipt.shm)] {
            match (lease,expected){
                (Some(lease),Some(file))=>verify(lease,file,false)?,
                (None,None)=>absent(&receipt.cache.path.join(name))?,
                _=>return Err(admit("recovery sidecar receipt/pin presence mismatch")),
            }
        }
        absent(&receipt.cache.path.join(JOURNAL))
    }
    fn verify_existing(&self,receipt:&RecoveryReceipt)->Result<()>{
        // SQLite may legitimately create an absent WAL/SHM during native open.
        // It must retain the exact admitted IDs for every preexisting sidecar.
        for (lease,expected) in [(&self.wal,&receipt.wal),(&self.shm,&receipt.shm)] {
            if let (Some(lease),Some(file))=(lease,expected){verify(lease,file,false)?;}
        }
        absent(&receipt.cache.path.join(JOURNAL))
    }
}
struct Proof {capture:ReceiptCapture,sidecars:Mutex<Option<SidecarPins>>}
impl RecoveryAuthorization for Proof {
    fn verify_before_open(&self,path:&Path)->std::result::Result<(),String>{
        // Admission calls this while holding the shared SQLite gate, immediately
        // before native open. Do not acquire that gate or enter SQLite here.
        let verify_all=||->Result<()>{
            self.capture.pins.validate_base(&self.capture.template)?;
            if self.capture.template.main.path.canonicalize().map_err(admit)?!=path {
                return Err(admit("recovery opener differs from the pinned main path"));
            }
            self.sidecars.lock().map_err(|_|admit("recovery sidecar pins poisoned"))?
                .as_ref().ok_or_else(||admit("recovery proof was already consumed"))?
                .verify_exact(&self.capture.template)
        };
        verify_all().map_err(|e|e.to_string())
    }
}
impl Proof {
    fn release_extra_pins(&self)->Result<()>{
        let mut sides=self.sidecars.lock().map_err(|_|admit("recovery sidecar pins poisoned"))?;
        sides.as_ref().ok_or_else(||admit("recovery proof already consumed"))?
            .verify_existing(&self.capture.template)?;
        // Called only after native recovery and real schema/identity/quick-check
        // steps have succeeded. SQLite now retains its own live WAL/SHM handles.
        drop(sides.take());Ok(())
    }
}

impl OwnedStore {
    pub fn receipt_capture(&self)->Result<ReceiptCapture>{
        self.validate_identity()?;
        self.validate_header()?;
        let parent_chain=self._parent_lease.compact_chain().map_err(admit)?;
        let receipt=RecoveryReceipt{
            format_version:6,parent_binding:self._parent_scope.binding(),parent_chain,
            cache:self._storage.inspect(&self.path).map_err(admit)?.file,
            temp:self._temp_lease.inspect(&self.path.join("temp")).map_err(admit)?.file,
            main:self.main_lease.inspect(&self.path.join(MAIN)).map_err(admit)?.file,
            owner:self._owner.inspect(&self.path.join("owner.lock")).map_err(admit)?.file,
            store_identity:self.identity()?,
            allocation_binding:allocation_binding(&self.path.join(MAIN))?.into(),wal:None,shm:None,
        };
        let pins=Arc::new(Pins{
            _parent_scope:self._parent_scope.clone(),parent:self._parent_lease.clone(),
            scope:self.scope.clone(),storage:self._storage.clone(),
            _temp_scope:self._temp_scope.clone(),temp:self._temp_lease.clone(),
            main:self.main_lease.clone(),owner:self._owner.clone(),
        });
        pins.validate_base(&receipt)?;
        Ok(ReceiptCapture{template:receipt,pins})
    }
    /// Exact live crash receipt. Does not checkpoint, flush, or close SQLite.
    pub fn recovery_receipt(&self)->Result<RecoveryReceipt>{self.receipt_capture()?.capture()}
    /// A clean receipt is taken AFTER checkpoint and close, and records no sides.
    pub fn close_with_receipt(mut self)->Result<RecoveryReceipt>{
        self.checkpoint()?;
        self.close_connection()?;
        self.sidecars_absent()?;
        let receipt=self.recovery_receipt()?;
        if receipt.wal.is_some()||receipt.shm.is_some(){return Err(admit("clean close retained sidecars"));}
        Ok(receipt)
    }
    /// Same-process selection transfer is issued only after both native close
    /// and the existing complete recovery-receipt checks have succeeded.
    pub fn close_with_selection_receipt(mut self,owner:&core::selection::Owner)->Result<(RecoveryReceipt,core::selection::SelectionTransfer)>{
        self.checkpoint()?;self.validate_identity()?;
        let policy=self.policy.as_ref().ok_or_else(||admit("compact connection closed"))?.clone();
        let work=policy.scope_work(Work::Read).map_err(admit)?;
        let store=self.store.take().ok_or_else(||admit("compact connection closed"))?;
        let result=store.close_with_selection_transfer(owner);
        let transfer=match result{Ok(t)=>t,Err(e)=>{self.failed=true;return Err(e.into())}};
        drop(work);self.policy=None;self.sidecars_absent()?;
        let receipt=self.recovery_receipt()?;
        if receipt.wal.is_some()||receipt.shm.is_some(){return Err(admit("clean close retained sidecars"))}
        Ok((receipt,transfer))
    }
    /// Recover only an exact trusted receipt. No marker lookup, directory search,
    /// create, migration, sidecar deletion, fallback open, or quarantine reset.
    pub fn recover(receipt:RecoveryReceipt,limits:Limits)->Result<Self>{
        receipt.validate_layout()?;
        let parent_scope=ReadScope::from_binding(receipt.parent_binding.clone()).map_err(admit)?;
        let parent_lease=Arc::new(parent_scope.compact_parent_lease(&receipt.parent()?.path).map_err(admit)?);
        if parent_lease.compact_chain().map_err(admit)?!=receipt.parent_chain {
            return Err(admit("recovery parent ancestor chain differs from receipt"));
        }
        let scope=ReadScope::from_binding(ReadBinding::InspectStore{version:1,cache:receipt.cache.clone()}).map_err(admit)?;
        let storage=Arc::new(scope.store_lease(&receipt.cache.path).map_err(admit)?.ok_or_else(||admit("recovery storage pin missing"))?);
        let temp_scope=ReadScope::from_binding(ReadBinding::InspectStore{version:1,cache:receipt.temp.clone()}).map_err(admit)?;
        let temp_lease=Arc::new(temp_scope.store_lease(&receipt.temp.path).map_err(admit)?.ok_or_else(||admit("recovery TEMP pin missing"))?);
        let owner=Arc::new(scope.compact_owner_lease().map_err(admit)?);
        verify(&owner,&receipt.owner,false)?;
        let main_lease=Arc::new(scope.compact_file_lease(MAIN).map_err(admit)?);
        verify(&main_lease,&receipt.main,false)?;
        let pins=Arc::new(Pins{
            _parent_scope:parent_scope.clone(),parent:parent_lease.clone(),scope:scope.clone(),storage:storage.clone(),
            _temp_scope:temp_scope.clone(),temp:temp_lease.clone(),main:main_lease.clone(),owner:owner.clone(),
        });
        pins.validate_base(&receipt)?;
        let sidecars=SidecarPins::from_receipt(&pins,&receipt)?;
        let proof=Arc::new(Proof{capture:ReceiptCapture{template:receipt.clone(),pins},sidecars:Mutex::new(Some(sidecars))});
        let factory=Factory::windows(&receipt.temp.path).map_err(admit)?;
        let mut owned=Self{
            store:None,policy:None,path:receipt.cache.path.clone(),limits,factory,scope,
            main_lease,main_id:receipt.main.id,_temp_scope:temp_scope,_temp_lease:temp_lease,
            _owner:owner,_storage:storage,_created:None,_parent_scope:parent_scope,_parent_lease:parent_lease,
            failed:false,identity:Some(receipt.store_identity),
        };
        let opened=match owned.factory.open_compact_recovery(&receipt.main.path,limits,proof.clone()){
            Ok(opened)=>opened,
            Err(e)=>{owned.failed=true;return Err(Failure::Native(e));},
        };
        owned.install_connection(opened,OpenMode::Recovery)?;
        // These execute real reads, not merely prepare LIMIT 0. Core also checks
        // the persisted identity BEFORE SETTINGS. Keep proof pins through both.
        owned.check()?;
        if let Err(e)=proof.release_extra_pins(){owned.failed=true;return Err(e);}
        Ok(owned)
    }
}

impl RecoveryReceipt {
    /// Trusted settings registry may only reopen its exact clean namespace child.
    pub(crate) fn clean_registry_binding(&self, namespace:&LocatedFile, name:&str)->Result<()> {
        self.validate_layout()?;
        if self.parent()?!=namespace || self.cache.path!=namespace.path.join(name)
            || self.wal.is_some() || self.shm.is_some() {
            return Err(admit("registered clean receipt namespace/child/sidecars mismatch"));
        }
        Ok(())
    }
}
impl RecoveryReceipt{pub(crate) fn registered_cache(&self)->&LocatedFile{&self.cache}}
