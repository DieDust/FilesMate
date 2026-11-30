//! One-shot, source-locked isolated continuation. Not a journal migration API.
use super::*;
use std::io::{Seek,SeekFrom};
#[path="successor_lineage.rs"]
mod lineage;

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::coordinator) struct Input {
    file: LocatedFile,
    bytes: u64,
    sha256: String,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::coordinator) struct Binding {
    version: u16,
    source: Input,
    records: Vec<Input>,
    digest: String,
    seen: BTreeSet<u64>,
    roots: Vec<LocatedFile>,
    destination: LocatedFile,
    claim: LocatedFile,
}
pub(in crate::coordinator) struct Guard {
    pub(in crate::coordinator) binding: Binding,
    // These deny writes/deletes for the entire preparation/action/terminal lifetime.
    files: Vec<(Input,File)>,
    _claim: File,
    _directories: Vec<File>,
}
fn suffix(path:&Path,suffix:&str)->PathBuf {
    let mut name=path.file_name().unwrap_or_default().to_os_string();name.push(suffix);path.with_file_name(name)
}
pub(super) fn destination(source:&Path)->PathBuf {suffix(source,".successor-v1.jsonl")}
// The immutable checkpoint chooses its already-authorized stable root, not its
// current journal parent. The directory itself is the retirement tombstone;
// losing the separate claim mapping must not restore the original writer.
pub(super) fn retirement_domain(source:&Path)->io::Result<Option<PathBuf>> {
    let mut f=fs::OpenOptions::new().read(true).share_mode(7).open(source)?;
    let mut bytes=Vec::new();std::io::Read::by_ref(&mut f).take(JOURNAL_LIMIT+1).read_to_end(&mut bytes)?;
    if bytes.len() as u64>JOURNAL_LIMIT{return Err(error("retirement input exceeds journal bound"));}
    let mut state=None;
    for line in bytes.split(|b|*b==b'\n').filter(|l|!l.is_empty()) {
        let row:serde_json::Value=serde_json::from_slice(line).map_err(io::Error::other)?;
        if row["event"]=="history_commit" {
            let candidate:DurableState=serde_json::from_value(row["state"].clone()).map_err(io::Error::other)?;
            let encodings=[serde_json::to_vec(&candidate).map_err(io::Error::other)?,
                stamp_receipt::legacy_recovery_bytes(&candidate).map_err(io::Error::other)?,
                stamp_receipt::legacy_bytes(&candidate).map_err(io::Error::other)?];
            if !encodings.iter().any(|v|row["sha256"].as_str()==Some(format!("{:x}",Sha256::digest(v)).as_str())) {
                return Err(error("retirement checkpoint checksum differs"));
            }
            state=Some(candidate);
        }
    }
    let state=state.ok_or_else(||error("retirement checkpoint missing"))?;
    if state.user_captured{return Ok(None);}
    if state.roots.is_empty()||state.roots.len()>2{return Err(error("retirement requires explicit bounded roots"));}
    let root=state.roots.iter().min_by_key(|r|(r.id.volume,r.id.object)).unwrap();platform::verify(root)?;
    let id=platform::identity(&f)?;
    Ok(Some(root.path.join(format!(".fm-successor-retired-v1-{:x}-{:x}",id.volume,id.object))))
}
pub(super) fn retired(source:&Path)->io::Result<bool> {
    if let Some(dir)=retirement_domain(source)? {if dir.try_exists()?{return Ok(true);}}
    Ok(destination(source).try_exists()?||staging(source).try_exists()?)
}
pub(super) fn claim(source:&Path)->io::Result<PathBuf> {
    Ok(retirement_domain(source)?.ok_or_else(||error("successor requires an isolated retirement domain"))?.join("claim.json"))
}
fn locked_directory(path:&Path)->io::Result<File> {
    // Zero desired-access metadata handles do not enforce deletion sharing.
    // Use a real read handle, retaining DELETE denial without blocking child I/O.
    let f=fs::OpenOptions::new().read(true).share_mode(3).custom_flags(0x02000000|0x00200000).open(path)?;
    let m=f.metadata()?;
    if !m.is_dir()||reparse(&m){return Err(error("successor directory replaced/reparse"));}Ok(f)
}
pub(super) fn staging(source:&Path)->PathBuf {suffix(source,".successor-v1.staging")}
fn locked(path:&Path)->io::Result<File> {
    let f=fs::OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path)?;
    let m=f.metadata()?;
    if !m.is_file()||reparse(&m){return Err(error("successor input is not an ordinary file"));}
    // A second hardlink name must not obtain a separate one-shot slot.
    use std::os::windows::io::AsRawHandle;
    #[link(name="kernel32")]
    unsafe extern "system" {fn GetFileInformationByHandle(handle:*mut std::ffi::c_void,info:*mut u32)->i32;}
    let mut info=[0u32;13];
    if unsafe{GetFileInformationByHandle(f.as_raw_handle(),info.as_mut_ptr())}==0 {return Err(io::Error::last_os_error());}
    if info[10]!=1{return Err(error("successor inputs must have one namespace link"));}
    Ok(f)
}
fn input(file:&mut File,limit:u64)->io::Result<Input> {
    let m=file.metadata()?;
    if m.len()>limit||!m.is_file()||reparse(&m){return Err(error("successor input exceeds bounds"));}
    file.seek(SeekFrom::Start(0))?;let mut bytes=Vec::new();
    std::io::Read::by_ref(file).take(limit+1).read_to_end(&mut bytes)?;
    if bytes.len() as u64!=m.len(){return Err(error("successor input changed while reading"));}
    Ok(Input{file:LocatedFile{id:platform::identity(file)?,path:fs::canonicalize(platform::path_of_handle(file)?)?},bytes:m.len(),sha256:format!("{:x}",Sha256::digest(bytes))})
}
fn paths(source:&Path)->io::Result<Vec<PathBuf>> {
    let dir=recovery_store::directory(source);
    let mut paths=Vec::new();
    match fs::symlink_metadata(&dir) {
        Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(paths),
        Ok(m) if m.is_dir()&&!reparse(&m)=>(),
        _=>return Err(error("successor independent store is replaced/inaccessible")),
    }
    let mut bytes=0u64;
    for entry in fs::read_dir(dir)? {
        let entry=entry?;let m=fs::symlink_metadata(entry.path())?;
        if !m.is_file()||reparse(&m){return Err(error("invalid independent store entry"));}
        bytes=bytes.saturating_add(m.len());paths.push(fs::canonicalize(entry.path())?);
        if bytes>64*1024*1024||paths.len()>12288{return Err(error("independent store exceeds bounds"));}
    }
    paths.sort();Ok(paths)
}
fn coherent(source:&Path,entries:&[recovery_state::Entry],seen:&BTreeSet<u64>,records:&[Input])->io::Result<()> {
    let mut used=BTreeSet::new();let mut keys=BTreeSet::new();
    for entry in entries {
        let key=entry.view.durable_key.as_ref().ok_or_else(||error("missing inherited durable key"))?;
        if !keys.insert(key)||entry.view.frozen||entry.view.issue.is_some()||entry.view.aggregate_failure.is_some()
            ||entry.view.operation.is_none_or(|id|!seen.contains(&id)) {
            return Err(error("unconfirmed inherited recovery entry"));
        }
        let mut versions=Vec::new();
        for version in 0..=2 {
            let path=recovery_store::record_path(source,entry,version)?;
            let path=std::path::absolute(path)?;
            if records.iter().any(|r|r.file.path==path) {
                let actual=recovery_store::read(&path,key,version)?;
                used.insert(path);versions.push((version,actual));
            }
        }
        let Some((0,intent))=versions.first() else{return Err(error("inherited intent missing"));};
        if versions.len()<2 || versions[1].0!=1 || versions.iter().any(|(_,v)|!recovery_store::same_intent(intent,v)) {
            return Err(error("inherited versions incomplete/incoherent"));
        }
        let last=&versions.last().unwrap().1;
        let a=&last.view;let b=&entry.view;
        if last.expected!=entry.expected||a.operation!=b.operation||a.source!=b.source||a.kind!=b.kind
            ||a.intended!=b.intended||a.observed!=b.observed||a.resolved!=b.resolved||a.parsing!=b.parsing
            ||a.staging!=b.staging||a.source_parsing!=b.source_parsing||a.durable_key!=b.durable_key {
            return Err(error("inherited typed expected/observed mapping differs"));
        }
    }
    if used.len()!=records.len(){return Err(error("unmapped independent record"));}Ok(())
}
impl Guard {
    pub(in crate::coordinator) fn revalidate(&self)->io::Result<()> {
        for (expected,f) in &self.files {
            let mut f=f.try_clone()?;
            let actual=input(&mut f,if expected.file==self.binding.source.file {JOURNAL_LIMIT}else{RECORD_LIMIT as u64})?;
            if &actual!=expected{return Err(error("retained successor input drift"));}
        }
        let actual=paths(&self.binding.source.file.path)?;
        if actual!=self.binding.records.iter().map(|r|r.file.path.clone()).collect::<Vec<_>>() {
            return Err(error("independent source inventory drift"));
        }
        for root in &self.binding.roots {platform::verify(root)?;}
        Ok(())
    }
}
/// The fresh real reader acquires and validates the origin; resume retains this guard.
pub(super) fn validate(file:&File,state:&DurableState,prepared:bool)->io::Result<Option<Guard>> {
    let actual=fs::canonicalize(platform::path_of_handle(file)?)?;
    let Some(b)=&state.successor else {
        if actual.file_name().is_some_and(|n|n.to_string_lossy().contains(".successor-v1.")) {
            return Err(error("successor provenance missing"));
        }
        return Ok(None);
    };
    if b.version!=1||state.user_captured||state.roots!=b.roots||state.uncertain
        ||b.destination.path!=destination(&b.source.file.path)||b.claim.path!=claim(&b.source.file.path)?
        ||platform::identity(file)?!=b.destination.id
        ||actual!=if prepared {staging(&b.source.file.path)}else{b.destination.path.clone()}
        ||!b.seen.is_subset(&state.seen) {
        return Err(error("invalid successor identity/domain/seen binding"));
    }
    let mut claim_file=locked(&b.claim.path)?;
    if platform::identity(&claim_file)?!=b.claim.id||claim_file.metadata()?.len()>RECORD_LIMIT as u64 {
        return Err(error("successor claim replaced/oversized"));
    }
    let mut bytes=Vec::new();claim_file.read_to_end(&mut bytes)?;
    let recorded:Binding=serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if &recorded!=b{return Err(error("single-source publication mapping differs"));}
    let mut source=locked(&b.source.file.path)?;
    if input(&mut source,JOURNAL_LIMIT)?!=b.source{return Err(error("source path/FileID/bytes/SHA drift"));}
    let (mut review,origin)=read_state_mode(&mut source,false)?;
    recovery_store::reconcile(&b.source.file.path,&mut review);
    let origin=origin.ok_or_else(||error("source typed checkpoint missing"))?;
    if review.status!=RecoveryStatus::Ready||origin.successor.is_some()||origin.user_captured
        ||origin.seen!=b.seen||origin.roots!=b.roots
        ||format!("{:x}",Sha256::digest(serde_json::to_vec(&origin).map_err(io::Error::other)?))!=b.digest {
        return Err(error("source typed digest/domain/high-water drift"));
    }
    let mut files=vec![(b.source.clone(),source)];
    let mut directories=Vec::new();
    directories.push(locked_directory(b.source.file.path.parent().ok_or_else(||error("source parent missing"))?)?);
    directories.push(locked_directory(b.claim.path.parent().ok_or_else(||error("retirement domain missing"))?)?);
    let dir=recovery_store::directory(&b.source.file.path);
    if dir.exists(){directories.push(locked_directory(&dir)?);}
    for root in &b.roots {
        let lease=locked_directory(&root.path)?;
        if platform::identity(&lease)?!=root.id{return Err(error("source root identity changed"));}
        directories.push(lease);
    }
    for expected in &b.records {
        let mut f=locked(&expected.file.path)?;
        if input(&mut f,RECORD_LIMIT as u64)?!=*expected{return Err(error("independent source record drift"));}
        files.push((expected.clone(),f));
    }
    coherent(&b.source.file.path,&origin.shell_recovery,&origin.seen,&b.records)?;
    // Every inherited expected tree and observation must remain present even after
    // a legitimate Undo changes transaction stacks/latest-for-identity flags.
    for inherited in &origin.shell_recovery {
        let Some(current)=state.shell_recovery.iter().find(|e|e.view.durable_key==inherited.view.durable_key) else{return Err(error("inherited recovery mapping lost"));};
        if current.expected!=inherited.expected||current.view.source!=inherited.view.source
            ||current.view.observed!=inherited.view.observed||current.view.resolved!=inherited.view.resolved
            ||current.view.operation!=inherited.view.operation||current.view.kind!=inherited.view.kind
            ||current.view.intended!=inherited.view.intended {
            return Err(error("inherited expected/observed provenance changed"));
        }
    }
    lineage::validate(file,&origin,state)?;
    // New reciprocal Shell receipts must also match the independent typed store.
    let inherited:BTreeSet<_>=origin.shell_recovery.iter().map(|e|e.view.durable_key.clone()).collect();
    let extra:Vec<_>=state.shell_recovery.iter().filter(|e|!inherited.contains(&e.view.durable_key)).cloned().collect();
    let mut local_records=Vec::new();
    for path in paths(&b.destination.path)? {
        let mut f=locked(&path)?;let r=input(&mut f,RECORD_LIMIT as u64)?;
        local_records.push(r.clone());files.push((r,f));
    }
    coherent(&b.destination.path,&extra,&state.seen,&local_records)?;
    let guard=Guard{binding:b.clone(),files,_claim:claim_file,_directories:directories};
    guard.revalidate()?;Ok(Some(guard))
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Step {BeforeWrite,AfterWrite,BeforeSync,AfterSync,Readback,AfterReadback,Rename}
impl Coordinator {
    /// Explicit preparation only; never performs a Shell operation. The source
    /// remains at its original name and can never obtain a second continuation.
    pub fn prepare_isolated_successor(roots:Vec<PathBuf>,source:&Path)->io::Result<Self> {
        Self::prepare_successor_with(roots,source,|_|Ok(()))
    }
    pub(super) fn prepare_successor_with(roots:Vec<PathBuf>,source:&Path,mut probe:impl FnMut(Step)->io::Result<()>)->io::Result<Self> {
        let source=fs::canonicalize(source)?;
        let f=locked(&source)?;
        let mut old=Self::resume_file(ExecutionScope::Isolated(roots.clone()),&source,f,false)?;
        if old.provenance.is_some()||old.uncertain||old.user_captured||old.undo.iter().chain(&old.redo).chain(&old.preserved).any(|t|t.blocked||!t.completed.is_empty()) {
            return Err(error("only original confirmed nonblocked isolated chains can continue"));
        }
        for tx in old.undo.iter().chain(&old.redo).chain(&old.preserved) {old.preflight_history(tx,&Cancel::default())?;}
        let mut state=old.durable_state()?;
        let origin=input(&mut old.journal,JOURNAL_LIMIT)?;
        let mut records=Vec::new();let mut locks=Vec::new();
        for path in paths(&source)? {let mut f=locked(&path)?;records.push(input(&mut f,RECORD_LIMIT as u64)?);locks.push(f);}
        coherent(&source,&state.shell_recovery,&state.seen,&records)?;
        let digest=format!("{:x}",Sha256::digest(serde_json::to_vec(&state).map_err(io::Error::other)?));
        // This irreversible claim is deliberately never cleaned up on failure.
        // An empty/torn claim stops both original resume and another preparation.
        let mut root_leases=Vec::new();
        for root in &state.roots {
            let lease=locked_directory(&root.path)?;
            if platform::identity(&lease)?!=root.id{return Err(error("retirement root identity changed"));}
            root_leases.push(lease);
        }
        let domain=retirement_domain(&source)?.ok_or_else(||error("isolated retirement domain missing"))?;
        fs::create_dir(&domain).map_err(|e|io::Error::new(e.kind(),format!("source identity already retired or retirement domain unavailable: {e}")))?;
        let claim_path=domain.join("claim.json");
        let mut claim_file=fs::OpenOptions::new().read(true).write(true).create_new(true).share_mode(1).open(&claim_path)?;
        let stage=staging(&source);let final_path=destination(&source);
        let mut staged=fs::OpenOptions::new().read(true).write(true).access_mode(0x80000000|0x40000000|0x10000).create_new(true).share_mode(1).open(&stage)?;
        let b=Binding{version:1,source:origin,records,digest,seen:state.seen.clone(),roots:state.roots.clone(),
            destination:LocatedFile{id:platform::identity(&staged)?,path:final_path.clone()},claim:platform::locate(&claim_path)?};
        let claim_bytes=serde_json::to_vec(&b).map_err(io::Error::other)?;
        if claim_bytes.len()>RECORD_LIMIT{return Err(error("successor binding exceeds record limit"));}
        claim_file.write_all(&claim_bytes)?;claim_file.sync_all()?;drop(claim_file);
        state.schema=2;state.successor=Some(b);
        let sha256=format!("{:x}",Sha256::digest(serde_json::to_vec(&state).map_err(io::Error::other)?));
        let mut bytes=serde_json::to_vec(&serde_json::json!({"event":"history_commit","sha256":sha256,"state":state})).map_err(io::Error::other)?;
        if bytes.len()>RECORD_LIMIT{return Err(error("successor checkpoint exceeds record limit"));}bytes.push(b'\n');
        probe(Step::BeforeWrite)?;staged.write_all(&bytes)?;probe(Step::AfterWrite)?;
        probe(Step::BeforeSync)?;staged.sync_all()?;probe(Step::AfterSync)?;probe(Step::Readback)?;
        let mut next=Self::resume_file(ExecutionScope::Isolated(roots),&stage,staged,true)?;
        let checkpoint=next.checkpoint_size()?;
        if next.journal.metadata()?.len().saturating_add((checkpoint.saturating_mul(3)+MAX_FRAME_BYTES*2+4096) as u64)>JOURNAL_LIMIT {
            return Err(error("successor next-inverse reservation unavailable"));
        }
        next.provenance.as_ref().ok_or_else(||error("readback lost provenance"))?.revalidate()?;
        probe(Step::AfterReadback)?;
        next.journal_path=final_path.clone();
        probe(Step::Rename)?;
        // Last fallible producer operation: a retained-handle no-replace rename.
        // Failure leaves the claim and actual unpublished staging, never a Ready final.
        mutations::rename_leased(&next.journal,&final_path)?;
        Ok(next)
    }
}
