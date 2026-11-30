//! Admission estimate, never an allocation guarantee. Preserve SQLite caps until
//! every writer and actual TEMP allocation is covered. No filesystem mutations.
use std::{collections::BTreeMap, path::{Path, PathBuf}};
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord)]
pub struct Volume(pub String);
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum Error { Overflow, Invalid(&'static str), Io(String), UnsupportedTemp,
    IdentityChanged(PathBuf), DuplicateFile(PathBuf), Space{volume:Volume,available:u64,required:u64} }
fn add(a:u64,b:u64)->Result<u64,Error>{a.checked_add(b).ok_or(Error::Overflow)}
fn mul(a:u64,b:u64)->Result<u64,Error>{a.checked_mul(b).ok_or(Error::Overflow)}
fn ceil(a:u64,b:u64)->Result<u64,Error>{if b==0{return Err(Error::Invalid("zero divisor"))} Ok(a/b+u64::from(a%b!=0))}
#[derive(Clone,Copy,Debug)]
pub enum Journal { Wal, Rollback, OffEphemeral }
#[derive(Clone,Copy,Debug)]
pub struct DbState { pub page_size:u64, pub pages:u64, pub freelist:u64,
    pub main_file_bytes:u64, pub wal_file_bytes:u64, pub shm_file_bytes:u64,
    pub journal_file_bytes:u64, pub journal:Journal }
/// Callers measure serialized keys, values, old values and FTS payloads, not
/// filesystem file contents. Existing row deletes/updates must include old data.
/// Unbounded range deletes, schema changes, VACUUM and FTS merges need their own
/// bounded plan and must not masquerade as zero-row batches.
#[derive(Clone,Copy,Debug)]
pub struct Batch { pub rows:u64, pub encoded_new_bytes:u64, pub encoded_old_bytes:u64,
    pub index_trees:u64, pub btree_height:u64, pub overflow_pages:u64,
    pub fts_extra_pages:u64, pub wal_passes:u64 }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Estimate { pub main_growth:u64,pub wal_growth:u64,pub shm_growth:u64,
    pub journal_growth:u64,pub dirty_pages:u64 }
/// A conservative configurable policy estimate, not a SQLite engine upper bound.
/// Includes B-tree split/path work, old overflow payload and explicit FTS work.
/// WAL frames may repeat a page: wal_passes must reflect spill behavior. A VFS
/// quota is required to make a true bound. Never derive this from max_page_count.
pub fn estimate(s:DbState,b:Batch)->Result<Estimate,Error>{
    if !(512..=65536).contains(&s.page_size)||!s.page_size.is_power_of_two()||s.freelist>s.pages
       ||b.rows==0||b.index_trees==0||b.btree_height==0||b.wal_passes==0 {
        return Err(Error::Invalid("invalid SQLite state or unbounded/empty work"));
    }
    // Reserve half a page for payload utilization/record overhead.
    let payload=ceil(add(b.encoded_new_bytes,b.encoded_old_bytes)?,s.page_size/2)?;
    let paths=mul(mul(b.rows,b.index_trees)?,mul(b.btree_height,2)?)?;
    let dirty=add(add(payload,paths)?,add(b.overflow_pages,b.fts_extra_pages)?)?;
    let growth_pages=dirty.saturating_sub(s.freelist);
    let target_main=mul(add(s.pages,growth_pages)?,s.page_size)?;
    // page_count may include pages present only in WAL: checkpoint backlog is
    // future main growth and must not disappear from the allowance.
    let main_growth=target_main.saturating_sub(s.main_file_bytes);
    let (wal_growth,shm_growth,journal_growth)=match s.journal {
        Journal::Wal=>{
            // Do not deduct existing WAL: a pinned reader can force appends.
            let frames=mul(dirty,b.wal_passes)?;
            let growth=add(mul(frames,add(s.page_size,24)?)?,if s.wal_file_bytes==0{32}else{0})?;
            let target_wal=add(s.wal_file_bytes,growth)?;
            let frame_count=ceil(target_wal.saturating_sub(32),add(s.page_size,24)?)?;
            // First wal-index region has 4062 frames; later regions have 4096.
            let regions=add(1,ceil(frame_count.saturating_sub(4062),4096)?)?;
            (growth,mul(regions,32768)?.saturating_sub(s.shm_file_bytes),0)
        },
        Journal::Rollback=> (0,0,add(mul(dirty,add(s.page_size,8)?)?,65536)?.saturating_sub(s.journal_file_bytes)),
        Journal::OffEphemeral => (0,0,0),
    };
    Ok(Estimate{main_growth,wal_growth,shm_growth,journal_growth,dirty_pages:dirty})
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Kind { Main,Wal,Shm,Rollback,Temp,MftStage,MftResolve }
#[derive(Clone,Debug)]
pub struct Allocation { pub path:PathBuf,pub kind:Kind,pub additional_peak:u64 }
/// SQLite TEMP is not necessarily env::temp_dir(). Only a caller that controls
/// all TEMP opens (e.g. a custom VFS) may construct Verified. PRAGMA database_list
/// and temp_store_directory alone do not establish every transient-file path.
pub enum TempPlan { Unresolved, Verified(Vec<Allocation>) }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Binding { pub volume:Volume,pub canonical:PathBuf }
pub trait Sampler {
    fn bind(&mut self,path:&Path)->Result<Binding,Error>;
    fn available(&mut self,volume:&Volume)->Result<u64,Error>;
}
#[derive(Clone,Debug)]
pub struct Demand {pub volume:Volume,pub additional_peak:u64,pub floor:u64}
pub struct Plan { bindings:Vec<(PathBuf,Binding)>,pub demands:Vec<Demand> }
/// Build and call revalidate_and_sample under the SAME global gate that remains
/// held through COMMIT/rollback and outcome publication. Each physical file once.
/// MFT node+resolved tables share one database: combine their Batch before this.
pub fn plan(sampler:&mut impl Sampler,mut files:Vec<Allocation>,temp:TempPlan,floor:u64)->Result<Plan,Error>{
    match temp {TempPlan::Unresolved=>return Err(Error::UnsupportedTemp),TempPlan::Verified(t)=>files.extend(t)}
    if files.is_empty()||floor<64*1024*1024{return Err(Error::Invalid("missing allocations or recovery floor below 64 MiB"))}
    let mut volumes=BTreeMap::<Volume,u64>::new();let mut seen=BTreeMap::new();let mut bindings=Vec::new();
    for a in files {let b=sampler.bind(&a.path)?;
        if seen.insert(b.canonical.clone(),()).is_some(){return Err(Error::DuplicateFile(a.path))}
        let n=volumes.entry(b.volume.clone()).or_default();*n=add(*n,a.additional_peak)?;
        bindings.push((a.path,b));
    }
    let demands=volumes.into_iter().map(|(volume,additional_peak)|{add(additional_peak,floor)?;Ok(Demand{volume,additional_peak,floor})}).collect::<Result<_,Error>>()?;
    Ok(Plan{bindings,demands})
}
impl Plan {
    /// Validate ALL destinations, sample ALL volumes, then permit SQL. A failed
    /// predicate has no side effects and does not debit other volume balances.
    pub fn revalidate_and_sample(&self,s:&mut impl Sampler)->Result<(),Error>{
        for (path,expected) in &self.bindings {if s.bind(path)?!=*expected{return Err(Error::IdentityChanged(path.clone()))}}
        for d in &self.demands {let available=s.available(&d.volume)?;let required=add(d.additional_peak,d.floor)?;
            if available<required{return Err(Error::Space{volume:d.volume.clone(),available,required})}
        } Ok(())
    }
}
/// Use the filename obtained from sqlite3_db_filename("main"), not a guessed
/// cache filename. Sidecars append their suffix to the entire path.
pub fn db_allocations(main:&Path,kind:Kind,e:Estimate,journal:Journal)->Vec<Allocation>{
    fn side(p:&Path,s:&str)->PathBuf{let mut n=p.as_os_str().to_os_string();n.push(s);n.into()}
    let mut a=vec![Allocation{path:main.into(),kind,additional_peak:e.main_growth}];
    match journal {Journal::Wal=>{
        a.push(Allocation{path:side(main,"-wal"),kind:Kind::Wal,additional_peak:e.wal_growth});
        a.push(Allocation{path:side(main,"-shm"),kind:Kind::Shm,additional_peak:e.shm_growth});
    },Journal::Rollback=>a.push(Allocation{path:side(main,"-journal"),kind:Kind::Rollback,additional_peak:e.journal_growth}),Journal::OffEphemeral=>{}}
    a
}
#[cfg(windows)] pub mod windows;
#[cfg(test)] mod tests;
#[cfg(feature="sqlite")]pub mod sqlite;
pub mod io_guard;
pub mod known_schema;

#[allow(dead_code)]
pub(crate) mod windows_compat;
