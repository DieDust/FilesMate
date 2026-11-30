//! Cached statistics of the immutable V1 snapshot actually admitted by the ordinary host.
//! A grant is for counts only. It never makes a search row, filename, size or path visible.
use super::{source_record::{SourceIdentity, SourceRecord}, verified_seed, VerifiedSeed};
use std::{fs::{self, File},io::{self, Read},os::windows::fs::{MetadataExt, OpenOptionsExt},path::{Path, PathBuf},sync::Mutex};

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
pub(crate) struct VerifiedSummary {
    pub(crate) indexed_files: Option<u64>,
    pub(crate) indexed_directories: Option<u64>,
    pub(crate) snapshot_bytes: Option<u64>,
    pub(crate) counts_enabled: bool,
    pub(crate) compound: bool,
}
// Only configuration changes and startup acquire this lock. Render never reads the filesystem.
static SETTINGS: Mutex<()> = Mutex::new(());
#[derive(serde::Deserialize,serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Preference { schema:u32, source_id:String, identity:SourceIdentity, allow:bool }
impl Preference {
    fn matches(&self, r:&SourceRecord)->bool{self.schema==1 && self.source_id==r.source_id && self.identity==r.identity}
}
fn pref_dir()->io::Result<PathBuf>{
    Ok(super::SELECTION_STORE.get().and_then(|p|p.parent()).ok_or_else(||io::Error::other("Profile unavailable"))?.join("snapshot-statistics"))
}
fn guarded_pref_dir(dir:PathBuf,create:bool)->io::Result<(PathBuf,File)>{
    if create && !dir.try_exists()? {
        match fm_platform_windows::private_directory::create(&dir) {Ok(())=>(),Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>(),Err(e)=>return Err(e)}
    }
    let lease=fm_platform_windows::directory_lease(&dir)?;
    fm_platform_windows::private_directory::verify(&dir)?;
    if !fm_platform_windows::private_directory::is_current_owner(&dir)?{return Err(io::Error::other("Other profile owner"));}
    Ok((dir,lease))
}
fn key(dir:&Path,r:&SourceRecord)->io::Result<PathBuf>{
    if !super::valid_source_id(&r.source_id){return Err(io::Error::other("Invalid source ID"))}
    Ok(dir.join(format!("{}.json",r.source_id.to_ascii_lowercase())))
}
fn read_pref(r:&SourceRecord)->io::Result<Option<bool>>{
    read_at(pref_dir()?,r)
}
fn read_at(dir:PathBuf,r:&SourceRecord)->io::Result<Option<bool>>{
    let (dir,_lease)=match guarded_pref_dir(dir,false){Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),result=>result?};
    let path=key(&dir,r)?;
    let f=match fs::OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(&path){
        Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),result=>result?
    };
    let m=f.metadata()?;
    if !m.is_file()||m.file_attributes()&0x400!=0||!fm_platform_windows::private_directory::is_current_owner(&path)?{return Err(io::Error::other("Invalid statistics preference"))}
    let mut b=Vec::new(); f.take(4097).read_to_end(&mut b)?;
    if b.len()>4096{return Err(io::Error::other("Statistics preference too large"))}
    let p:Preference=serde_json::from_slice(&b).map_err(io::Error::other)?;
    if !p.matches(r){return Err(io::Error::other("Statistics preference identity mismatch"))}
    Ok(Some(p.allow))
}
fn write_pref(r:&SourceRecord,allow:bool)->Result<(),String>{
    write_at(pref_dir().map_err(|_|"Profile unavailable")?,r,allow)
}
fn write_at(dir:PathBuf,r:&SourceRecord,allow:bool)->Result<(),String>{
    let (dir,_lease)=guarded_pref_dir(dir,true).map_err(|_|"Cannot verify the private statistics settings directory")?;
    let path=key(&dir,r).map_err(|_|"Invalid statistics source ID")?;
    let bytes=serde_json::to_vec(&Preference{schema:1,source_id:r.source_id.clone(), identity:r.identity.clone(),allow}).map_err(|_|"Cannot save statistics setting")?;
    super::write_small(&path,&bytes)
}
// Reading a public/imported source is not evidence of earlier permission. Migrate ONLY a local,
// per-drive, FilesMate-created private output which the current Windows account owns. Do not infer
// this from a drive letter, an open source record, a PID or a previous session's elevation.
fn owned_base(r:&SourceRecord,authority:&Path)->bool{
    let Some(dir)=r.current.snapshot_path.parent() else{return false};
    if !super::is_commit(authority)||authority.parent()!=Some(dir) ||
       !dir.file_name().and_then(|s|s.to_str()).is_some_and(super::valid_source_id){return false}
    let selected=[true,false].into_iter().find_map(|pending|{
        let p=super::scoped_choice_path(&r.source_id,pending).ok()?;
        match p.try_exists(){Ok(false)=>None,Ok(true)=>Some(super::read_scoped(&p,&r.source_id).ok()),Err(_)=>Some(None)}
    }).flatten();
    selected.is_some_and(|c|c.identity==r.identity && c.record_path==authority)
     && fm_platform_windows::private_directory::owned_index_output(dir).unwrap_or(false)
     && fm_platform_windows::private_directory::is_current_owner(&r.current.snapshot_path).unwrap_or(false)
}
fn enabled(ticket:&VerifiedSeed)->bool{
    match read_pref(&ticket.record){Ok(Some(allow))=>allow,Ok(None)=>owned_base(&ticket.record,&ticket.authority_path),Err(_)=>false}
}
// The host has already hashed and checked this exact file and pins its file AND ancestry against
// changes until it exits. No second hash/full-file read or scan; authenticate the ticket around IO.
fn read_snapshot(r:&SourceRecord,allow:bool)->VerifiedSummary{
    let mut s=VerifiedSummary{counts_enabled:allow,..Default::default()};
    let Ok(mut f)=File::open(&r.current.snapshot_path) else{return s};
    let Ok(m)=f.metadata() else{return s};
    if !m.is_file()||m.file_attributes()&0x400!=0{return s}
    s.snapshot_bytes=Some(m.len());
    if !allow{return s}
    let mut h=[0u8;86];
    if f.read_exact(&mut h).is_ok(){if let Some((files,dirs))=counts(&h,r){
        s.indexed_files=Some(files);s.indexed_directories=Some(dirs);
    }} s
}
// SLIDX v14 SnapshotFormat.WriteHeader: fixed offsets before .NET variable-length strings.
// A future on-disk layout is deliberately unknown until tested. Zero is valid, not missing.
fn counts(h:&[u8;86],r:&SourceRecord)->Option<(u64,u64)>{
    let i=|n:usize|i32::from_le_bytes(h[n..n+4].try_into().unwrap());
    if &h[..8]!=b"SLIDX\0\0\0" || i(8)!=14 || h[50..54]!=r.identity.volume_serial.to_le_bytes()
       || h[54..70]!=r.identity.root_file_id.to_le_bytes()||h[70..78]!=r.current.journal_id.to_le_bytes()
       || h[78..86]!=r.current.applied_usn.to_le_bytes(){return None}
    let rows=u64::try_from(i(12)).ok()?;let files=u64::try_from(i(40)).ok()?;let dirs=u64::try_from(i(44)).ok()?;
    (files+dirs==rows).then_some((files,dirs))
}
pub(super) fn refresh(ticket:&VerifiedSeed) {
    if ticket.compound.is_some(){return} // An overlay never reuses V1 header counts.
    let Ok(_l)=SETTINGS.lock() else{return};if super::validate_verified_seed(ticket).is_err(){return}let s=read_snapshot(&ticket.record,enabled(ticket));
    let _=verified_seed::cache_summary(ticket,s);
}
pub(super) fn remember_live_scope(r:&SourceRecord,allow:bool)->Result<(),String>{
    let _l=SETTINGS.lock().map_err(|_|"Statistics settings unavailable")?;
    match read_pref(r){Ok(None)=>write_pref(r,allow),Ok(Some(_))=>Ok(()),Err(_)=>Err("Ownership of the statistics settings could not be verified".into())}
}
fn set_grant(ticket:&VerifiedSeed,allow:bool)->Result<(),String>{
    let _l=SETTINGS.lock().map_err(|_|"Statistics settings unavailable")?;
    super::validate_verified_seed(ticket)?;
    if ticket.compound.is_some(){
        // There is no post-start count channel. Discard prior values and require a newly
        // authenticated handshake after (re-)enabling. Never read the V1-only numbers here.
        if !allow{verified_seed::cache_summary(ticket,VerifiedSummary{compound:true,..Default::default()})?;}
        write_pref(&ticket.record,allow)?;
        return verified_seed::cache_summary(ticket,VerifiedSummary{compound:true,counts_enabled:allow,..Default::default()});
    }
    // A denial is applied to this session even if its persistence fails.
    if !allow{verified_seed::cache_summary(ticket,read_snapshot(&ticket.record,false))?;}
    write_pref(&ticket.record,allow)?;
    super::validate_verified_seed(ticket)?;
    verified_seed::cache_summary(ticket,read_snapshot(&ticket.record,allow))
}
pub(crate) fn allow_snapshot_counts_for_verified_source(ticket:&VerifiedSeed)->Result<(),String>{set_grant(ticket,true)}
pub(crate) fn revoke_snapshot_counts_for_verified_source(ticket:&VerifiedSeed)->Result<(),String>{set_grant(ticket,false)}
pub(crate) fn verified_summary_for(root:&Path)->Option<VerifiedSummary>{
    if crate::search_process::manager() { return crate::search_process_index::drive(root).summary; }
verified_seed::cached_for(root)}

#[cfg(test)]
mod tests{
    use super::*;
    fn record()->SourceRecord{serde_json::from_slice(include_bytes!("fixtures/v1.json")).unwrap()}
    fn header(r:&SourceRecord,f:i32,d:i32)->[u8;86]{
        let mut h=[0;86];h[..8].copy_from_slice(b"SLIDX\0\0\0");
        h[8..12].copy_from_slice(&14i32.to_le_bytes());h[12..16].copy_from_slice(&(f+d).to_le_bytes());
        h[40..44].copy_from_slice(&f.to_le_bytes());h[44..48].copy_from_slice(&d.to_le_bytes());
        h[50..54].copy_from_slice(&r.identity.volume_serial.to_le_bytes());h[54..70].copy_from_slice(&r.identity.root_file_id.to_le_bytes());
        h[70..78].copy_from_slice(&r.current.journal_id.to_le_bytes());h[78..86].copy_from_slice(&r.current.applied_usn.to_le_bytes());h
    }
    #[test]fn actual_header_supports_zero_and_rejects_ambiguous_or_mismatched_totals(){
        let r=record();assert_eq!(counts(&header(&r,0,0),&r),Some((0,0)));
        let h=header(&r,50,12);assert_eq!(counts(&h,&r),Some((50,12)));
        for i in [0,8,12,40,44,50,54,70,78]{let mut bad=h;bad[i]^=1;assert_eq!(counts(&bad,&r),None);}
        assert_eq!(counts(&header(&r,-1,2),&r),None);
    }
    #[test]fn filesize_is_disk_length_not_runtime_memory_and_ungranted_never_decodes_header(){
        let mut r=record();
        let path=std::env::temp_dir().join(format!("fm-snapshot-statistics-{}-{}.idx",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        r.current.snapshot_path=path.clone();std::fs::write(&path,header(&r,4,2)).unwrap();
        let s=read_snapshot(&r,false);assert_eq!((s.snapshot_bytes,s.indexed_files,s.indexed_directories,s.counts_enabled),(Some(86),None,None,false));
        let s=read_snapshot(&r,true);assert_eq!((s.indexed_files,s.indexed_directories),(Some(4),Some(2)));
        std::fs::write(&path,b"old").unwrap();let s=read_snapshot(&r,true);assert_eq!((s.snapshot_bytes,s.indexed_files),(Some(3),None));
        std::fs::remove_file(path).unwrap();assert_eq!(read_snapshot(&r,true).snapshot_bytes,None);
    }
    #[test]fn private_profile_round_trip_denial_and_malformed_state_fail_closed(){
        let base=std::env::temp_dir().join(format!("fm-index-pref-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&base).unwrap();let dir=base.join("snapshot-statistics");let r=record();
        assert_eq!(read_at(dir.clone(),&r).unwrap(),None);
        write_at(dir.clone(),&r,true).unwrap();assert_eq!(read_at(dir.clone(),&r).unwrap(),Some(true));
        let mut next=r.clone();next.current.generation="f".repeat(32);assert_eq!(read_at(dir.clone(),&next).unwrap(),Some(true));
        next.identity.volume_serial+=1;assert!(read_at(dir.clone(),&next).is_err());
        write_at(dir.clone(),&r,false).unwrap();assert_eq!(read_at(dir.clone(),&r).unwrap(),Some(false));
        let file=key(&dir,&r).unwrap();fs::write(&file,b"{}").unwrap();assert!(read_at(dir.clone(),&r).is_err());
        fs::remove_file(file).unwrap();fs::remove_dir(dir).unwrap();fs::remove_dir(base).unwrap();
    }
    #[test]fn saved_policy_is_source_and_full_identity_bound_not_generation_authority(){
        let r=record();let p=Preference{schema:1,source_id:r.source_id.clone(),identity:r.identity.clone(),allow:false};
        for i in 0..4 {let mut x=r.clone();match i{0=>x.source_id="2".repeat(32),1=>x.identity.volume_serial+=1,2=>x.identity.root_file_id+=1,_=>x.identity.volume_guid="other".into()};assert!(!p.matches(&x));}
        let mut n=r.clone();n.current.generation="1".repeat(32);assert!(p.matches(&n));assert!(!p.allow);
    }
}

#[path="versioned_source.rs"] mod summary_versions;
use super::source_record;
use sha2::{Digest,Sha256};

// Used only for the startup decision; returned values contain no filenames from indexed rows.
fn read_head(head:&Path)->Option<(summary_versions::Compound,String)>{
    if !head.is_absolute() || head.components().any(|p|matches!(p,std::path::Component::ParentDir)) ||
       head.file_name()?.to_str()? != "current.compound.source.json" {return None}
    let f=fs::OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(head).ok()?;
    let m=f.metadata().ok()?;if !m.is_file() || m.file_attributes()&0x400!=0 || m.len()>32768{return None}
    let mut b=Vec::new();f.take(32769).read_to_end(&mut b).ok()?;
    let summary_versions::VersionedSourceRecord::V2(c)=summary_versions::VersionedSourceRecord::from_bytes(&b).ok()? else{return None};
    Some((c,format!("{:x}",Sha256::digest(&b))))
}
#[cfg(test)]
fn base_matches(r:&SourceRecord,b:&SourceRecord)->bool{
    r.schema==b.schema && r.source_id==b.source_id && r.identity==b.identity && r.current==b.current
}
fn private_delta(head:&Path,c:&summary_versions::Compound)->bool{
    let Some(dir)=head.parent() else{return false};
    dir.file_name().and_then(|s|s.to_str()).is_some_and(super::valid_source_id)
    && c.delta.path==dir.join(format!("{}.delta",c.generation))
    && fm_platform_windows::private_directory::owned_index_output(dir).unwrap_or(false)
    && [head,c.delta.path.as_path()].iter().all(|p|fs::symlink_metadata(p).is_ok_and(|m|m.is_file() && m.file_attributes()&0x400==0)
       && fm_platform_windows::private_directory::is_current_owner(p).unwrap_or(false))
}
// Hold the application's short head-read pin across authorization + Host admission. No persistent
// grant ever authorizes a different source/volume; an absent grant needs BOTH private outputs.
fn current_compound_grant(r:&SourceRecord,head:&Path,selected:Option<(&str,&str)>)->bool{
    let Some((c,digest))=read_head(head) else{return false};
    if !head.parent().is_some_and(|dir|c.matches_seed(r,dir)) || selected.is_some_and(|(g,sha)|g!=c.generation || !sha.eq_ignore_ascii_case(&digest)){return false}
    match read_pref(r){
        Ok(Some(v))=>v,
        Ok(None)=>r.current.snapshot_path.parent().is_some_and(|d|owned_base(r,&d.join("current.source.json"))) && private_delta(head,&c),
        Err(_)=>false
    }
}
pub(super) fn compound_matches(r:&SourceRecord,head:&Path,generation:&str,sha:&str)->bool{
    read_head(head).is_some_and(|(c,actual)|head.parent().is_some_and(|dir|c.matches_seed(r,dir))&&c.generation==generation&&actual.eq_ignore_ascii_case(sha))
}
pub(super) fn compound_counts_allowed(record:&SourceRecord,authority:&Path)->bool{
    let Ok(_guard)=SETTINGS.lock() else{return false};current_compound_grant(record,authority,None)
}
fn compound_receipt(r:&SourceRecord,id:&verified_seed::CompoundTag,requested:bool,h:&serde_json::Value)->Result<VerifiedSummary,String>{
    if h["source_id"].as_str()!=Some(r.source_id.as_str()) || h["generation"].as_str()!=Some(id.generation.as_str())
       || h["source_authority_path"].as_str().map(Path::new)!=Some(id.head.as_path())
       || !h["source_authority_sha256"].as_str().is_some_and(|v|v.eq_ignore_ascii_case(&id.sha256)) {
        return Err("Compound summary belongs to a different source or generation".into())
    }
    let mut summary=VerifiedSummary{compound:true, counts_enabled:requested,..Default::default()};
    if !requested{
        if h["telemetry_scope"]!="ordinary_visible_unaggregated" ||
           ["indexed_files","indexed_directories","loaded_index_bytes"].iter().any(|k|h.get(k).is_none_or(|v|!v.is_null())){
            return Err("Unexpected unapproved compound totals".into())
        }
    }else{
        if h["telemetry_scope"]!="ordinary_visible_authorized_counts"{return Err("Compound statistics scope mismatch".into())}
        // The authenticated v2 host returns the exact decoded overlay totals and logical lengths
        // of the pinned base and delta artifacts (not RSS, directory usage or allocated clusters).
        let n=|k:&str|h[k].as_u64().ok_or_else(||"Invalid or missing compound summary".to_owned());
        let files=n("indexed_files")?;let dirs=n("indexed_directories")?;let bytes=n("loaded_index_bytes")?;
        if files.checked_add(dirs).is_none()||bytes==0{return Err("Invalid compound summary bounds".into())}
        summary.indexed_files=Some(files);summary.indexed_directories=Some(dirs);summary.snapshot_bytes=Some(bytes);
    }
    Ok(summary)
}
/// Called once only after PID/endpoint, exact typed compound binding, immutable audits and current
/// head SHA admission succeed. Token and receiver lifetime are checked again on atomic install.
pub(super) fn register_compound_summary(ticket:&VerifiedSeed,requested_counts:bool,h:&serde_json::Value)->Result<(),String>{
    let _g=SETTINGS.lock().map_err(|_|"Statistics settings unavailable")?;
    let id=ticket.compound.as_ref().ok_or("A compound verification ticket is required")?;
    let mut summary=compound_receipt(&ticket.record,id,requested_counts,h)?;
    if requested_counts && !current_compound_grant(&ticket.record,&id.head,Some((&id.generation,&id.sha256))){
        summary=VerifiedSummary{compound:true,..Default::default()};
    }
    verified_seed::cache_first_compound_summary(ticket,summary)
}

#[cfg(test)]mod compound_tests{
    use super::*;
    fn setup()->(SourceRecord,verified_seed::CompoundTag,serde_json::Value){
        let r:SourceRecord=serde_json::from_slice(include_bytes!("fixtures/v1.json")).unwrap();
        let id=verified_seed::CompoundTag{head:r"C:\owned\current.compound.source.json".into(),generation:"a1".repeat(16),sha256:"b2".repeat(32)};
        let h=serde_json::json!({"source_id":r.source_id,"source_authority_path":id.head,"source_authority_sha256":id.sha256,"generation":id.generation,"telemetry_scope":"ordinary_visible_authorized_counts","indexed_files":12,"indexed_directories":0,"loaded_index_bytes":4500});
        (r,id,h)
    }
    #[test]fn exact_generation_current_scope_zero_counts_and_two_artifact_bytes(){
        let (r,id,h)=setup();let x=compound_receipt(&r,&id,true,&h).unwrap();assert!(x.compound);assert_eq!((x.indexed_files,x.indexed_directories,x.snapshot_bytes),(Some(12),Some(0),Some(4500)));
        for k in ["generation","source_authority_path","source_authority_sha256","source_id","telemetry_scope"]{let mut bad=h.clone();bad[k]="foreign".into();assert!(compound_receipt(&r,&id,true,&bad).is_err());}
        for k in ["indexed_files","indexed_directories","loaded_index_bytes"]{let mut bad=h.clone();bad[k]=(-2).into();assert!(compound_receipt(&r,&id,true,&bad).is_err());}
    }
    #[test]fn unapproved_never_accepts_values_or_wrong_scope(){
        let (r,id,mut h)=setup();assert!(compound_receipt(&r,&id,false,&h).is_err());h["telemetry_scope"]="ordinary_visible_unaggregated".into();
        for k in ["indexed_files","indexed_directories","loaded_index_bytes"]{h[k]=serde_json::Value::Null;}
        let s=compound_receipt(&r,&id,false,&h).unwrap();assert_eq!((s.snapshot_bytes,s.indexed_files,s.indexed_directories),(None,None,None));
        for k in ["indexed_files","indexed_directories","loaded_index_bytes"]{let mut bad=h.clone();bad[k]=0.into();assert!(compound_receipt(&r,&id,false,&bad).is_err());}
    }
    #[test]fn matching_source_requires_exact_base_path_digest_and_watermark_not_just_same_volume(){
        let(r,_,_)=setup();let mut b=r.clone();assert!(base_matches(&r,&b));b.current.snapshot_sha256="1".repeat(64);assert!(!base_matches(&r,&b));
        b=r.clone();b.current.applied_usn+=1;assert!(!base_matches(&r,&b));b=r.clone();b.current.snapshot_path=r"C:\elsewhere.idx".into();assert!(!base_matches(&r,&b));
    }
}

/// Hold only the verified immutable artifact and its already authorized numbers until
/// snapshot route CAS. UI cannot present a static source without the matching serving Host.
pub(super) fn stage_stopped_summary(t:&VerifiedSeed)->Result<(),String>{let _g=SETTINGS.lock().map_err(|_|"Statistics unavailable")?;verified_seed::validate(t)?;if t.compound.is_some(){return Err("Expected V1 ticket".into())}verified_seed::cache_summary(t,read_snapshot(&t.record,enabled(t)))}
