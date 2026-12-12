//! Read-only, bounded display hints. Execution still runs preflight_history and its leases.
use super::*;
use history::{HistoryDirection, HistorySnapshot, HistoryTransaction};
use std::{collections::BTreeMap, io::{Seek, SeekFrom}, os::windows::io::AsRawHandle, time::{Duration, Instant}};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Availability { #[default] Unchecked, Available, Changed, Missing, Replaced, Occupied, Unavailable }
impl Availability {
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Self::Available => None,
            Self::Unchecked => Some("history.card.check_pending"),
            Self::Changed => Some("history.card.file_changed"),
            Self::Missing => Some("history.card.file_missing"),
            Self::Replaced => Some("history.card.file_replaced"),
            Self::Occupied => Some("history.card.path_occupied"),
            Self::Unavailable => Some("history.card.check_unavailable"),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckedTransaction {
    pub operation: u64,
    pub direction: HistoryDirection,
    pub remaining: usize,
    pub completed: usize,
    pub state: Availability,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryChecks {
    pub next_operation_id: Option<u64>,
    pub transactions: Vec<CheckedTransaction>,
}
impl HistoryChecks {
    pub fn state(&self, snapshot: &HistorySnapshot, tx: &HistoryTransaction, direction: HistoryDirection) -> Availability {
        if self.next_operation_id != snapshot.next_operation_id { return Availability::Unchecked; }
        self.transactions.iter().find(|c|c.operation==tx.operation && c.direction==direction
            && c.remaining==tx.remaining_actions && c.completed==tx.completed_actions)
            .map_or(Availability::Unchecked, |c|c.state)
    }
}
struct Item {
    root: LocatedFile,
    stamp: Option<Stamp>,
    recycle: Option<platform::direct_recycle::Receipt>,
    recycle_leaf: bool,
}
fn item_path(root:&Path,relative:&Path)->PathBuf {if relative.as_os_str().is_empty(){root.to_owned()}else{root.join(relative)}}
struct Plan { key: CheckedTransaction, items: Vec<Item>, targets: Vec<(PathBuf, LocatedFile, Option<FileId>)>, expected: BTreeSet<PathBuf> }
pub struct Probe { next: Option<u64>, plans: Vec<Plan> }
impl Coordinator {
    /// Clone only the two actionable tips; callers run this on a worker and release the coordinator.
    pub fn history_probe(&self) -> Probe {
        let snapshot=self.history_snapshot();
        let mut plans=Vec::new();
        for (direction,tx,enabled) in [(HistoryDirection::Undo,self.undo.last(),snapshot.can_undo),
            (HistoryDirection::Redo,self.redo.last(),snapshot.can_redo)] {
            if !enabled {continue;}
            let Some(tx)=tx else {continue;};
            let mut items=Vec::new();let mut targets=Vec::new();let mut expected=BTreeSet::new();
            for action in tx.inverse.iter().chain(&tx.completed) {
                let (file,stamps)=match action {
                    Inverse::Remove{file,stamp}|Inverse::MoveBack{file,stamp,..}=>(file,stamp),
                    Inverse::Restore(s)=>(&s.shell.file,&s.stamp),
                    Inverse::MoveBackIdentity{file,..}|Inverse::RecycleIdentity{file,..}=>{
                        items.push(Item{root:file.clone(),stamp:None,recycle:None,recycle_leaf:matches!(action,Inverse::RecycleIdentity{..})});
                        continue;
                    }
                    Inverse::RestoreDirect { record, .. } => {
                        items.push(Item{root:record.item.clone(),stamp:None,recycle:Some(record.clone()),recycle_leaf:false});
                        continue;
                    }
                };
                // Background hints only check the root, like direct recycle.
                // Execution always rechecks the whole tree before moving it.
                if tree_manifest::summarized(stamps) {
                    items.push(Item { root: file.clone(), stamp: None, recycle: None, recycle_leaf: false });
                    continue;
                }
                for stamp in stamps {expected.insert(item_path(&file.path,&stamp.relative.path));items.push(Item{root:file.clone(),stamp:Some(stamp.clone()),recycle:None,recycle_leaf:false});}
            }
            for action in &tx.inverse {
                let target=match action {Inverse::MoveBack{original,parent,..}|Inverse::MoveBackIdentity{original,parent,..}=>Some((original,parent)),Inverse::Restore(s)=>Some((&s.original,&s.parent)),
                    Inverse::RestoreDirect { record, parent } => Some((&record.source.path, parent)), _=>None};
                if let Some((original,parent))=target {
                    // Paths being vacated by this same transaction are permitted by execution preflight.
                    let alias=matches!(action,Inverse::MoveBack{file,..} if file.path.file_name().and_then(|n|n.to_str()).zip(original.file_name().and_then(|n|n.to_str())).is_some_and(|(a,b)|a!=b && a.eq_ignore_ascii_case(b)) && file.path.parent()==original.parent());
                    if !tx.inverse.iter().any(|a|match a {Inverse::MoveBack{file,..}|Inverse::MoveBackIdentity{file,..}|Inverse::Remove{file,..}|Inverse::RecycleIdentity{file,..}=>file.path==*original,_=>false}) {
                        let alias_id=if alias {match action {Inverse::MoveBack{file,..}=>Some(file.id),_=>None}}else{None};
                        targets.push((original.clone(),parent.clone(),alias_id));
                    }
                }
            }
            plans.push(Plan{key:CheckedTransaction{operation:tx.id,direction,remaining:tx.inverse.len(),completed:tx.completed.len(),state:Availability::Unchecked},items,targets,expected});
        }
        Probe{next:snapshot.next_operation_id,plans}
    }
}
#[derive(Clone, PartialEq, Eq)]
struct Token { id: FileId, size: u64, modified: u64, changed: i64, directory: bool, attributes: u32 }
fn token(file:&File) -> io::Result<Token> {
    #[repr(C)] struct Basic {created:i64,accessed:i64,written:i64,changed:i64,attributes:u32}
    #[link(name="kernel32")] unsafe extern "system" {
        fn GetFileInformationByHandleEx(handle:*mut std::ffi::c_void,kind:u32,info:*mut std::ffi::c_void,size:u32)->i32;
    }
    let meta=file.metadata()?;
    if reparse(&meta) || !meta.is_dir()&&!meta.is_file() {return Err(error("unsupported metadata"));}
    let mut basic=Basic{created:0,accessed:0,written:0,changed:0,attributes:0};
    if unsafe{GetFileInformationByHandleEx(file.as_raw_handle(),0,&mut basic as *mut _ as *mut _,std::mem::size_of::<Basic>() as u32)}==0 {return Err(io::Error::last_os_error());}
    Ok(Token{id:platform::identity(file)?,size:if meta.is_file(){meta.len()}else{0},modified:if meta.is_file(){meta.modified()?.duration_since(std::time::UNIX_EPOCH).map_err(io::Error::other)?.as_nanos() as u64}else{0},changed:basic.changed,directory:meta.is_dir(),attributes:basic.attributes})
}
fn metadata(path:&Path)->io::Result<File>{fs::OpenOptions::new().access_mode(0x80).share_mode(7).custom_flags(0x02000000|0x00200000).open(path)}
fn classify(e:io::Error)->Availability {if e.kind()==io::ErrorKind::NotFound {Availability::Missing}else{Availability::Unavailable}}
struct Proof { token:Token, hash:Sha256, offset:u64, stream:usize, complete:bool, directory:Option<fs::ReadDir> }
struct Scan { key:CheckedTransaction, cursor:usize, target_cursor:usize, proofs:BTreeMap<PathBuf,Proof> }
#[derive(Default)]
pub struct ProbeCache { scans:Vec<Scan>, rotate:bool }
#[derive(Debug, Default, Serialize)]
pub struct ProbeStats { pub metadata_reads:u64, pub hashed_bytes:u64, pub cache_hits:u64 }
impl ProbeCache {
    /// One quantum has a 4 MiB byte allowance and a 20 ms cooperative deadline.
    /// Metadata/digest proofs persist between quanta; no open content handles persist.
    pub fn check(&mut self,mut probe:Probe)->(HistoryChecks,ProbeStats) {
        let mut stats=ProbeStats::default();
        let deadline=Instant::now()+Duration::from_millis(20);
        self.scans.retain(|s|probe.plans.iter().any(|p|same_key(&s.key,&p.key)));
        let mut checks=HistoryChecks{next_operation_id:probe.next,transactions:Vec::new()};
        if self.rotate {probe.plans.reverse();}self.rotate=!self.rotate;
        for plan in probe.plans {
            if !self.scans.iter().any(|s|same_key(&s.key,&plan.key)) {self.scans.push(Scan{key:plan.key.clone(),cursor:0,target_cursor:0,proofs:BTreeMap::new()});}
            let scan=self.scans.iter_mut().find(|s|same_key(&s.key,&plan.key)).unwrap();
            let mut blocked=None;
            while scan.target_cursor<plan.targets.len() && Instant::now()<deadline {
                let (path,parent,alias)=&plan.targets[scan.target_cursor];stats.metadata_reads+=1;
                match platform::locate(&parent.path) {Ok(f) if f.id==parent.id=>{},Ok(_)=>{blocked=Some(Availability::Replaced);break;},Err(e)=>{blocked=Some(classify(e));break;}}
                match path_occupied(path){
                    Ok(true) if alias.is_some_and(|id|platform::locate(path).is_ok_and(|f|f.id==id))=>{},
                    Ok(true)=>{blocked=Some(Availability::Occupied);break;},Ok(false)=>{},Err(e)=>{blocked=Some(classify(e));break;}
                }
                scan.target_cursor+=1;
            }
            if let Some(state)=blocked {scan.key.state=state;scan.cursor=0;scan.target_cursor=0;}
            else if scan.target_cursor==plan.targets.len() {
                while scan.cursor<plan.items.len() && Instant::now()<deadline && stats.hashed_bytes<4*1024*1024 {
                    let item=&plan.items[scan.cursor];
                    let result=if let Some(recycle)=&item.recycle {
                        stats.metadata_reads+=2;
                        recycle.verify().map(|()| true).map_err(classify)
                    } else if let Some(stamp)=&item.stamp {
                        let path=item_path(&item.root.path,&stamp.relative.path);
                        inspect_item(stamp,&path,&plan.expected,&mut scan.proofs,&mut stats,deadline)
                    } else {
                        stats.metadata_reads+=1;
                        match platform::inspect(&item.root.path) {
                            Ok(entry) if entry.file.id==item.root.id && (!entry.is_link || item.recycle_leaf)=>Ok(true),
                            Ok(_)=>Err(Availability::Replaced),
                            Err(e)=>Err(classify(e)),
                        }
                    };
                    match result {
                        Ok(true)=>scan.cursor+=1,
                        Ok(false)=>{scan.key.state=Availability::Unchecked;break;},
                        Err(state)=>{scan.key.state=state;scan.cursor=0;scan.target_cursor=0;break;},
                    }
                }
                if scan.cursor==plan.items.len() {scan.key.state=Availability::Available;scan.cursor=0;scan.target_cursor=0;}
            }
            checks.transactions.push(scan.key.clone());
        }
        checks.transactions.sort_by_key(|c|(c.operation,if c.direction==HistoryDirection::Undo{0}else{1}));
        (checks,stats)
    }
}
fn same_key(a:&CheckedTransaction,b:&CheckedTransaction)->bool {a.operation==b.operation&&a.direction==b.direction&&a.remaining==b.remaining&&a.completed==b.completed}
fn inspect_item(stamp:&Stamp,path:&Path,expected:&BTreeSet<PathBuf>,proofs:&mut BTreeMap<PathBuf,Proof>,stats:&mut ProbeStats,deadline:Instant)->Result<bool,Availability> {
    let handle=metadata(path).map_err(classify)?;let observed=token(&handle).map_err(classify)?;stats.metadata_reads+=1;
    if observed.id!=stamp.file.id {return Err(Availability::Replaced);}
    if observed.directory!=stamp.directory || observed.size!=stamp.size || observed.modified!=stamp.modified {return Err(Availability::Changed);}
    if proofs.get(path).is_none_or(|p|p.token!=observed) {
        let names = streams::list(&handle).map_err(classify)?;
        if names.len() != stamp.streams.len()
            || names.iter().zip(&stamp.streams).any(|((name, size), stamp)| {
                *name != stamp.name || *size != stamp.size
            })
        { return Err(Availability::Changed); }
        let directory = if observed.directory { Some(fs::read_dir(path).map_err(classify)?) } else { None };
        proofs.insert(path.to_owned(), Proof {
            token: observed.clone(), hash: Sha256::new(), offset: 0,
            stream: usize::from(observed.directory), complete: false, directory,
        });
    }
    let proof = proofs.get_mut(path).unwrap();
    if proof.complete { stats.cache_hits += 1; return Ok(true); }
    if let Some(entries) = &mut proof.directory {
        loop {
            if Instant::now() >= deadline { return Ok(false); }
            match entries.next() {
                Some(Ok(entry)) if expected.contains(&entry.path()) => {},
                Some(Ok(_)) => return Err(Availability::Changed),
                Some(Err(error)) => return Err(classify(error)),
                None => break,
            }
        }
        proof.directory = None;
    }
    let mut buffer = [0u8; 64 * 1024];
    while proof.stream <= stamp.streams.len() {
        let mut input = if proof.stream == 0 {
            fs::OpenOptions::new().read(true).share_mode(7).custom_flags(0x00200000)
                .open(path).map_err(classify)?
        } else {
            let named = &stamp.streams[proof.stream - 1];
            streams::open(path, &named.name, observed.id).map_err(classify)?
        };
        if token(&handle).map_err(classify)? != observed {
            proofs.remove(path);
            return Ok(false);
        }
        input.seek(SeekFrom::Start(proof.offset)).map_err(classify)?;
        loop {
            if Instant::now() >= deadline || stats.hashed_bytes >= 4 * 1024 * 1024 { return Ok(false); }
            let allowance = (4 * 1024 * 1024 - stats.hashed_bytes).min(buffer.len() as u64) as usize;
            let n = input.read(&mut buffer[..allowance]).map_err(classify)?;
            if n == 0 { break; }
            proof.hash.update(&buffer[..n]);
            proof.offset += n as u64;
            stats.hashed_bytes += n as u64;
        }
        let (expected_size, expected_digest) = if proof.stream == 0 {
            (stamp.size, stamp.digest)
        } else {
            let named = &stamp.streams[proof.stream - 1];
            (named.size, named.digest)
        };
        let digest = proof.hash.finalize_reset().into();
        let digest = if proof.stream == 0 {
            tree_manifest::content_digest(digest, observed.attributes)
        } else { digest };
        if proof.offset != expected_size || digest != expected_digest {
            return Err(Availability::Changed);
        }
        proof.offset = 0;
        proof.stream += 1;
    }
    if token(&handle).map_err(classify)?!=observed {proofs.remove(path);return Ok(false);}
    proof.complete=true;
    Ok(true)
}

#[cfg(test)]
#[path="history_availability_tests.rs"]
mod tests;
