//! Immutable, checksummed intent/receipt records independent of the main journal.
//! A filesystem mutation and this store cannot be committed atomically.
use super::*;
use super::recovery_state::Entry;
use std::collections::BTreeMap;

const STORE_LIMIT:u64=64*1024*1024;
const FILE_LIMIT:u64=8*1024*1024;
const COUNT_LIMIT:usize=12_288;
#[derive(Serialize,Deserialize)]
struct Payload {schema:u16,version:u8,entry:Entry}
#[derive(Serialize,Deserialize)]
struct Envelope {sha256:String,payload:Payload}

pub(super) fn key()->io::Result<String> {
    Ok(format!("fm-shell-{:x}-{:x}-{:x}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(io::Error::other)?.as_nanos(),
        IDS.fetch_add(1,Ordering::Relaxed)))
}
fn valid_key(key:&str)->bool {
    key.starts_with("fm-shell-") && key.len()<=128 && key.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'-')
}
pub(super) fn directory(journal:&Path)->PathBuf {
    let mut name=journal.file_name().unwrap_or_default().to_os_string();name.push(".shell-recovery-v1");journal.with_file_name(name)
}
pub(super) fn record_path(journal:&Path,entry:&Entry,version:u8)->io::Result<PathBuf> {
    let key=entry.view.durable_key.as_deref().ok_or_else(||error("recovery key missing"))?;
    if !valid_key(key)||version>2{return Err(error("invalid recovery record key/version"));}
    Ok(directory(journal).join(format!("{key}.{version}.json")))
}
fn budget(dir:&Path)->io::Result<(u64,usize)> {
    let mut bytes=0u64;let mut count=0usize;
    for item in fs::read_dir(dir)? {
        // On Windows the directory entry already contains no-follow metadata.
        // Avoid reopening every previous record for each item in the batch.
        let item=item?;let meta=item.metadata()?;
        if reparse(&meta)||!meta.is_file(){return Err(error("unexpected recovery store entry; no cleanup"));}
        bytes=bytes.saturating_add(meta.len());count+=1;
        if bytes>STORE_LIMIT||count>COUNT_LIMIT{return Err(error("recovery store budget exceeded; no eviction"));}
    }
    Ok((bytes,count))
}
// Read-only reservation for forward intent/observation and the reciprocal restore
// intent/observation/publication. It does not create a directory, record or lease.
pub(super) fn reserve_lifecycle(journal:&Path,record_bound:usize,records:usize)->io::Result<()> {
    let dir=directory(journal);
    let (used,count)=match fs::symlink_metadata(&dir) {
        Err(e) if e.kind()==io::ErrorKind::NotFound=>(0,0),
        Ok(meta) if meta.is_dir()&&!reparse(&meta)=>budget(&dir)?,
        _=>return Err(error("recovery directory inaccessible or replaced; no recycling")),
    };
    if record_bound as u64>FILE_LIMIT || used.saturating_add((record_bound as u64).saturating_mul(6).saturating_add(8192))>STORE_LIMIT
        || count.saturating_add(records)>COUNT_LIMIT {
        return Err(error("complete Recycle/Undo independent recovery reservation unavailable; no recycling"));
    }
    Ok(())
}
pub(super) fn write(journal:&Path,entry:&Entry,version:u8)->io::Result<()> {
    let path=record_path(journal,entry,version)?;let dir=directory(journal);
    match fs::create_dir(&dir){Ok(())=>(),Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>(),Err(e)=>return Err(e)}
    let meta=fs::symlink_metadata(&dir)?;
    if reparse(&meta)||!meta.is_dir(){return Err(error("recovery directory replaced/reparse; no mutation"));}
    let _directory_lease=mutations::mutation_lease(&dir)?;
    let payload=Payload{schema:1,version,entry:entry.clone()};
    let digest=format!("{:x}",Sha256::digest(serde_json::to_vec(&payload).map_err(io::Error::other)?));
    let mut bytes=serde_json::to_vec(&Envelope{sha256:digest,payload}).map_err(io::Error::other)?;bytes.push(b'\n');
    if bytes.len() as u64>FILE_LIMIT{return Err(error("recovery record exceeds reservation"));}
    let (used,count)=budget(&dir)?;
    let reservation=if version==0{(bytes.len() as u64).saturating_mul(3).saturating_add(8192)}else{bytes.len() as u64};
    if used.saturating_add(reservation)>STORE_LIMIT||count.saturating_add(if version==0{3}else{1})>COUNT_LIMIT{return Err(error("recovery store capacity unavailable; no eviction"));}
    // Never overwrite/truncate an existing intent, receipt, or foreign occupant.
    let mut file=fs::OpenOptions::new().write(true).create_new(true).share_mode(1).open(path)?;
    file.write_all(&bytes)?;file.sync_all()
}
pub(super) fn read(path:&Path,key:&str,version:u8)->io::Result<Entry> {
    let mut file=fs::OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path)?;
    let metadata=file.metadata()?;
    if reparse(&metadata)||!metadata.is_file()||metadata.len()>FILE_LIMIT{return Err(error("invalid recovery file"));}
    let mut bytes=Vec::new();std::io::Read::by_ref(&mut file).take(FILE_LIMIT+1).read_to_end(&mut bytes)?;
    if bytes.len() as u64>FILE_LIMIT||!bytes.ends_with(b"\n"){return Err(error("torn recovery record"));}
    let record:Envelope=serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    let digest=format!("{:x}",Sha256::digest(serde_json::to_vec(&record.payload).map_err(io::Error::other)?));
    let valid_digest=record.sha256==digest
        || record.sha256==format!("{:x}",Sha256::digest(
            stamp_receipt::compact_v1_bytes(&record.payload).map_err(io::Error::other)?))
        || record.sha256==format!("{:x}",Sha256::digest(
            stamp_receipt::legacy_recovery_bytes(&record.payload).map_err(io::Error::other)?));
    let payload=record.payload;
    if payload.schema!=1||payload.version!=version||payload.entry.view.durable_key.as_deref()!=Some(key)||!valid_digest
        ||!payload.entry.valid_proof()||payload.entry.metadata_len()?>UNDO_METADATA_LIMIT {
        return Err(error("invalid recovery checksum/schema/provenance"));
    }
    Ok(payload.entry)
}
fn empty_snapshot()->history::HistorySnapshot {
    history::HistorySnapshot{checks:Default::default(),completed_move:None,shell_recovery:vec![],next_operation_id:None,undo:vec![],redo:vec![],preserved:vec![],
        recent:vec![],retained_bytes:0,can_undo:false,can_redo:false,outcome_unknown:true}
}
pub(super) fn unavailable(primary:io::Error)->history::RecoveryReview {
    history::RecoveryReview{status:history::RecoveryStatus::OutcomeUnknown,notice:format!("Main journal unavailable: {primary}; independent recovery records require review; no replay"),snapshot:None}
}
pub(super) fn same_intent(a:&Entry,b:&Entry)->bool {
    a.view.source==b.view.source && a.view.operation==b.view.operation && a.view.kind==b.view.kind
        && a.view.intended==b.view.intended && a.view.staging==b.view.staging && a.view.source_parsing==b.view.source_parsing
        && a.view.durable_key==b.view.durable_key && a.expected==b.expected && a.direct==b.direct
}
fn verify_locations(entry:&mut Entry) {
    let view=&mut entry.view;let mut candidates=vec![view.source.path.clone(),view.intended.clone()];
    if let Some((_,path))=&view.observed{candidates.push(path.clone());}
    if let Some(file)=&view.resolved{candidates.push(file.path.clone());}
    if let Some(path)=&view.staging{candidates.push(path.clone());}
    candidates.sort();candidates.dedup();let mut found=Vec::new();
    for path in candidates {
        if let Ok(file)=platform::locate(&path) {
            if file.id==view.source.id && match &entry.direct {
                Some(record) if file == record.item => record.verify().is_ok(),
                // locate() already matched the exact no-follow identity, including a
                // dangling link. Reconciliation is read-only and never replays a rename.
                Some(record) => file == record.source && record.valid(),
                None => verify_receipt(&file, &entry.expected, &Cancel::default(), None).unwrap_or(false),
            } {found.push(file);}
        }
    }
    let detail=if found.len()==1 {
        let file=found.pop().unwrap();
        if view.resolved.as_ref().is_none_or(|old|old.path!=file.path){view.parsing=None;}
        if file.path==view.source.path {
            if let Some(parsing)=view.source_parsing.as_ref().filter(|p|platform::locate(Path::new(p)).is_ok_and(|f|f.id==file.id)){view.parsing=Some(parsing.clone());}
        }
        view.resolved=Some(file);
        "one candidate verified"
    }else if found.is_empty(){"no candidate verified; native intent remains unresolved"}
    else{"multiple candidate names match the proof; ambiguous, no inferred action"};
    view.frozen=true;view.latest_for_identity=true;
    view.issue=Some(format!("Unacknowledged persistent Shell intent/receipt: {detail}; inspect original/intended/observed locations; no automatic retry"));
    view.phase="restart reconciliation; read-only, no replay".into();
}
pub(super) fn reconcile(journal:&Path,review:&mut history::RecoveryReview) {
    let dir=directory(journal);let metadata=match fs::symlink_metadata(&dir){
        Err(e) if e.kind()==io::ErrorKind::NotFound=>return,
        Ok(m) if m.is_dir()&&!reparse(&m)=>m,
        _=>{mark_unknown(review,"Independent recovery store inaccessible or replaced");return;}
    };drop(metadata);
    if let Err(e)=budget(&dir){mark_unknown(review,&format!("Independent recovery store cannot be safely read: {e}"));return;}
    let mut records:BTreeMap<String,BTreeMap<u8,Entry>>=BTreeMap::new();let mut invalid=false;
    let items=match fs::read_dir(&dir){Ok(items)=>items,Err(e)=>{mark_unknown(review,&format!("Recovery enumeration failed: {e}"));return;}};
    for item in items {
        let item=match item{Ok(item)=>item,Err(_)=>{invalid=true;continue;}};
        let filename=item.file_name();let name=filename.to_string_lossy();
        let parsed=name.strip_suffix(".json").and_then(|s|s.rsplit_once('.')).and_then(|(key,v)|v.parse::<u8>().ok().filter(|v|*v<=2).map(|v|(key,v)));
        let Some((key,version))=parsed.filter(|(key,_)|valid_key(key)) else{invalid=true;continue;};
        match read(&item.path(),key,version){Ok(entry)=>{records.entry(key.into()).or_default().insert(version,entry);},Err(_)=>invalid=true}
    }
    let confirmed=review.status==history::RecoveryStatus::Ready
        ||review.status==history::RecoveryStatus::Legacy&&review.snapshot.is_some();
    let mut pending=Vec::new();
    for (key,mut versions) in records {
        let coherent=versions.get(&0).is_some_and(|intent|versions.values().all(|entry|same_intent(intent,entry)));
        if !coherent{invalid=true;}
        let mut entry=versions.pop_last().unwrap().1;
        let checkpoint=review.snapshot.as_ref().and_then(|s|s.shell_recovery.iter().find(|v|v.durable_key.as_deref()==Some(&key)));
        if confirmed&&coherent&&checkpoint.is_some_and(|v|v.source==entry.view.source&&v.intended==entry.view.intended
            &&v.kind==entry.view.kind&&v.resolved==entry.view.resolved&&v.observed==entry.view.observed){continue;}
        // A checksum-validated main checkpoint can contribute an observation even
        // when its uncertainty prevents resume, e.g. independent-store failure.
        if entry.view.observed.is_none()&&entry.view.resolved.is_none() {
            if let Some(view)=checkpoint.filter(|v|v.source==entry.view.source&&v.intended==entry.view.intended&&v.kind==entry.view.kind){entry.view=view.clone();}
        }
        verify_locations(&mut entry);pending.push(entry.view);
    }
    if invalid||!pending.is_empty(){
        mark_unknown(review,"Independent recovery records include unacknowledged, incomplete or invalid writes; no resume/replay");
        let snapshot=review.snapshot.get_or_insert_with(empty_snapshot);
        for view in pending {
            if let Some(existing)=snapshot.shell_recovery.iter_mut().find(|v|v.durable_key==view.durable_key){*existing=view;}
            else{snapshot.shell_recovery.push(view);}
        }
    }
}
fn mark_unknown(review:&mut history::RecoveryReview,notice:&str) {
    review.status=history::RecoveryStatus::OutcomeUnknown;
    review.notice.push_str(" ");review.notice.push_str(notice);
    if let Some(snapshot)=review.snapshot.as_mut(){snapshot.can_undo=false;snapshot.can_redo=false;snapshot.outcome_unknown=true;snapshot.completed_move=None;}
}
