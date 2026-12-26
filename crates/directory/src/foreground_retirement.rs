//! Bounded retirement of unowned roots after foreground directory publication.
use super::*;
use std::collections::VecDeque;
const MAX_STEPS:usize=128;
const MAX_DEPTH:usize=64;
#[derive(Clone,Debug,PartialEq,Eq)]
struct Frame{id:i64,parent:Option<i64>,after:i64}
#[derive(Clone,Debug,PartialEq,Eq)]
struct RetireJob {
    root: i64,
    identity: (Vec<u8>, i64, i64),
    frames: Vec<Frame>,
    complete: bool,
    charge: Option<(usize, usize)>,
}
#[derive(Debug)]struct Batch{steps:usize,deleted:usize,complete:bool}
impl RetireJob {
 fn begin(c:&Catalog,root:RowId,charge:Option<(usize, usize)>)->Result<Self>{
  let (path,volume,object,parent)=c.db.query_row("SELECT path,volume,object,parent FROM node WHERE id=?",[root.0],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,Option<i64>>(3)?))).map_err(err)?;
  if parent.is_some(){return Err("retirement requires a root".into());}
  if c.db.query_row("SELECT EXISTS(SELECT 1 FROM panel WHERE root=?)",[root.0],|r|r.get::<_,bool>(0)).map_err(err)? {return Err("root still owned".into());}
  Ok(Self{root:root.0,identity:(path,volume,object),frames:vec![Frame{id:root.0,parent:None,after:0}],complete:false,charge})
 }
 fn batch(&mut self,c:&Catalog,steps:usize,cancelled:bool)->Result<Batch>{
  if cancelled{return Err("retirement cancelled".into());}
  if steps==0||steps>MAX_STEPS{return Err("invalid retirement step budget".into());}
  if self.complete{return Ok(Batch{steps:0,deleted:0,complete:true});}
  let tx=c.db.unchecked_transaction().map_err(err)?;
  if tx.query_row("SELECT EXISTS(SELECT 1 FROM panel WHERE root=?)",[self.root],|r|r.get::<_,bool>(0)).map_err(err)?{return Err("retirement root rebound".into());}
  let identity=tx.query_row("SELECT path,volume,object FROM node WHERE id=? AND parent IS NULL",[self.root],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?))).map_err(err)?;
  if identity!=self.identity{return Err("retirement identity changed".into());}
  // Statements remain transaction-scoped and are dropped before commit.
  let mut parent_stmt=tx.prepare("SELECT parent FROM node WHERE id=?").map_err(err)?;
  let mut child_stmt=tx.prepare("SELECT id FROM node WHERE parent=? AND id>? ORDER BY id LIMIT 1").map_err(err)?;
  let mut delete_stmt=tx.prepare("DELETE FROM node WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM node child WHERE child.parent=?1) AND NOT EXISTS(SELECT 1 FROM panel WHERE root=?1)").map_err(err)?;
  // Validate retained ancestry before touching any node. No full subtree scan.
  for f in &self.frames {
   let parent=parent_stmt.query_row([f.id],|r|r.get::<_,Option<i64>>(0)).map_err(err)?;
   if parent!=f.parent{return Err("retirement ancestry changed".into());}
  }
  let mut next=self.frames.clone();let mut used=0;let mut deleted=0;
  // A flat directory needs no descent or per-file cursor. Keep the same
  // transaction, step limit and leaf guards as the depth-first path below.
  if next.len() == 1 && !tx.query_row(
      "SELECT EXISTS(SELECT 1 FROM node WHERE parent=? AND dir=1)", [self.root],
      |row| row.get::<_, bool>(0),
  ).map_err(err)? {
      let (count, last) = tx.query_row(
          "SELECT count(*),max(id) FROM
             (SELECT id FROM node WHERE parent=? AND id>? ORDER BY id LIMIT ?)",
          params![self.root, next[0].after, steps],
          |row| Ok((row.get::<_, usize>(0)?, row.get::<_, Option<i64>>(1)?)),
      ).map_err(err)?;
      if let Some(last) = last {
          let n = tx.execute(
              "DELETE FROM node WHERE parent=? AND id>? AND id<=? AND dir=0
                 AND NOT EXISTS(SELECT 1 FROM node child WHERE child.parent=node.id)
                 AND NOT EXISTS(SELECT 1 FROM panel WHERE root=node.id)",
              params![self.root, next[0].after, last],
          ).map_err(err)?;
          if n != count { return Err("retirement range contains a non-leaf or live node".into()); }
          next[0].after = last;
          used = n;
          deleted = n;
      }
  }
  while used<steps && !next.is_empty(){
   used+=1;let f=next.last().unwrap().clone();
   let child=child_stmt.query_row(params![f.id,f.after],|r|r.get::<_,i64>(0)).optional().map_err(err)?;
   if let Some(id)=child {
    if next.len()>=MAX_DEPTH{return Err("retirement depth budget exceeded".into());}
    next.push(Frame{id,parent:Some(f.id),after:0});
   }else{
    // Guard against a late insertion below the cursor: never cascade a subtree.
    let n=delete_stmt.execute([f.id]).map_err(err)?;
    if n!=1{return Err("retirement node no longer an unowned leaf".into());}
    deleted+=1;next.pop();if let Some(parent)=next.last_mut(){parent.after=f.id;}
   }
  }
  drop(delete_stmt);drop(child_stmt);drop(parent_stmt);
  tx.commit().map_err(err)?;
  self.frames=next;self.complete=self.frames.is_empty();
  Ok(Batch{steps:used,deleted,complete:self.complete})
 }
}

pub(super) const SCHEMA:&str="CREATE TABLE IF NOT EXISTS navigation_retiring(root INTEGER PRIMARY KEY REFERENCES node(id) ON DELETE CASCADE);";
pub(super) const DEBT_BYTES:usize=64*1024*1024;
pub(super) const DEBT_NODES:usize=49152;
const USED_DB_BYTES:i64=384*1024*1024;
const MAX_QUEUED_ROOTS: usize = 16;
pub(super) struct State {
    pub(super) enabled: bool,
    jobs: VecDeque<RetireJob>,
    halted: bool,
}
impl Default for State {
    fn default() -> Self {
        let product_default = crate::FOREGROUND_RETIRE_PRODUCT_DEFAULT.load(std::sync::atomic::Ordering::Acquire);
        Self {
            enabled: configured_enabled(std::env::var_os("FM_EXPERIMENT_FOREGROUND_RETIRE").as_deref(), product_default),
            jobs: VecDeque::new(),
            halted: false,
        }
    }
}
impl Catalog {
    /// A same-session replacement can arrive after close but before the first
    /// retirement slice. Never recover a different root or a partially walked tree.
    pub(super) fn untouched(&self, root: RowId, file: &LocatedFile) -> bool {
        let state = self.foreground_retirement.borrow();
        state.enabled && !state.halted && state.jobs.iter().any(|job| {
            job.root == root.0 && !job.complete
                && job.frames.as_slice() == [Frame { id: root.0, parent: None, after: 0 }]
                && job.identity == (raw(&file.path), file.id.volume as i64, file.id.object as i64)
        })
    }

    // Only call following a committed removal of the corresponding quarantine marker.
    pub(super) fn finish_handoff(&self, root: RowId) {
        self.foreground_retirement.borrow_mut().jobs.retain(|job| job.root != root.0);
    }

 pub(crate) fn enable_browse_retirement(&mut self) {
  self.foreground_retirement.get_mut().enabled =
      configured_enabled(std::env::var_os("FM_EXPERIMENT_FOREGROUND_RETIRE").as_deref(), true);
 }
 pub(super) fn try_defer_retirement(&self,root:RowId,nodes:usize,bytes:usize,evicted:&[i64])->Result<bool>{
  self.queue_retirement(root, Some((nodes, bytes)), evicted)
 }
 pub(super) fn try_defer_oversized_retirement(&self, root: RowId) -> Result<bool> {
  self.queue_retirement(root, None, &[])
 }
 fn queue_retirement(&self, root: RowId, charge: Option<(usize, usize)>, evicted: &[i64]) -> Result<bool> {
  let mut state=self.foreground_retirement.borrow_mut();
  if !state.enabled || state.halted {return Ok(false);}
  let rejected=|reason:&str|{if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("retirement_rejected",Path::new(""),serde_json::json!({"root":root.0,"reason":reason,"nodes":charge.map(|x|x.0),"bytes":charge.map(|x|x.1),"debt_cap":DEBT_BYTES,"node_cap":DEBT_NODES}));}false};
  if state.jobs.len() >= MAX_QUEUED_ROOTS {
      return Ok(rejected("queue_full"));
  }
  // Share the original node and byte limits across outstanding cache
  // evictions. Keep each reservation until its final commit or handoff,
  // even if a job has only one slice left. Oversized listings still count
  // toward the root and database limits but were never charged to the LRU.
  if let Some((nodes, bytes)) = charge {
      if nodes == 0 || bytes == 0 || nodes > DEBT_NODES || bytes > DEBT_BYTES {
          return Ok(rejected("debt_limit"));
      }
      let (mut remaining_nodes, mut remaining_bytes) = (DEBT_NODES - nodes, DEBT_BYTES - bytes);
      for (held_nodes, held_bytes) in state.jobs.iter().filter_map(|job| job.charge) {
          if nodes <= MAX_STEPS {
              return Ok(rejected("single_slice"));
          }
          if held_nodes > remaining_nodes || held_bytes > remaining_bytes {
              return Ok(rejected("debt_limit"));
          }
          remaining_nodes -= held_nodes;
          remaining_bytes -= held_bytes;
      }
  }
  let used=self.db.query_row("SELECT (page_count-freelist_count)*page_size FROM pragma_page_count,pragma_freelist_count,pragma_page_size",[],|r|r.get::<_,i64>(0)).map_err(err)?;
  if used>USED_DB_BYTES{return Ok(rejected("database_headroom"));}
  // Check directory depth before admitting a job so a deep branch cannot
  // reserve a retirement slot without being able to drain it.
  let too_deep:bool=self.db.query_row("WITH RECURSIVE parents(id,depth) AS (
      VALUES(?1,0) UNION ALL
      SELECT n.id,p.depth+1 FROM parents p JOIN node n ON n.parent=p.id
      WHERE n.dir=1 AND p.depth+1<?2
    ) SELECT EXISTS(SELECT 1 FROM parents p JOIN node n ON n.parent=p.id WHERE p.depth=?2-1)",
    params![root.0,MAX_DEPTH as i64],|r|r.get(0)).map_err(err)?;
  if too_deep{return Ok(rejected("depth_limit"));}
  let job=RetireJob::begin(self,root,charge)?;
  let tx=self.db.unchecked_transaction().map_err(err)?;
  tx.execute("INSERT INTO navigation_retiring(root) VALUES(?)",[root.0]).map_err(err)?;
  for &other in evicted.iter().filter(|&&id|id!=root.0) {Self::evict_inactive(&tx,other)?;}
  tx.commit().map_err(err)?;
  state.jobs.push_back(job);
  if fm_contracts::directory_timing::enabled() {
      if let Some((nodes, bytes)) = charge {
          fm_contracts::directory_timing::emit("retirement_admitted", Path::new(""),
              serde_json::json!({"root":root.0,"nodes":nodes,"debt_bytes":bytes,"debt_cap":DEBT_BYTES,"node_cap":DEBT_NODES,"used_database_bytes":used,"used_database_admission_cap":USED_DB_BYTES}));
      } else {
          fm_contracts::directory_timing::emit("retirement_oversized_queued", Path::new(""),
              serde_json::json!({"root":root.0,"queued_roots":state.jobs.len(),"used_database_bytes":used}));
      }
  }
  Ok(true)
 }
 pub(crate) fn foreground_retirement_pending(&self)->bool {let s=self.foreground_retirement.borrow();!s.jobs.is_empty()&&!s.halted}
 pub(crate) fn pump_foreground_retirement(&self)->Result<()> {
  let mut state=self.foreground_retirement.borrow_mut();if state.halted{return Ok(());}
  let Some(job)=state.jobs.front_mut()else{return Ok(());};let root=job.root;let start=std::time::Instant::now();
  match job.batch(self,MAX_STEPS,false){
   Ok(batch)=>{if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("retirement_batch",Path::new(""),serde_json::json!({"root":root,"steps":batch.steps,"deleted":batch.deleted,"complete":batch.complete,"duration_ms":start.elapsed().as_secs_f64()*1000.}));}
    if batch.complete{state.jobs.pop_front();}Ok(())},
   Err(error)=>{state.halted=true;if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("retirement_halted",Path::new(""),serde_json::json!({"root":root,"error":error}));}Err(error)}
  }
 }
 pub(super) fn ensure_not_retiring(&self,node:RowId)->Result<()> {
  if !self.foreground_retirement.borrow().enabled{return Ok(());}
  // Fast no-debt path. The DB marker is authoritative while a batch borrows State.
  let marked=self.db.query_row("SELECT EXISTS(SELECT 1 FROM navigation_retiring)",[],|r|r.get::<_,bool>(0)).map_err(err)?;
  if !marked{return Ok(());}
  let retired=self.db.query_row("WITH RECURSIVE ancestors(id,parent) AS(SELECT id,parent FROM node WHERE id=?1 UNION SELECT n.id,n.parent FROM node n JOIN ancestors a ON n.id=a.parent) SELECT EXISTS(SELECT 1 FROM ancestors a JOIN navigation_retiring r ON a.id=r.root)",[node.0],|r|r.get::<_,bool>(0)).map_err(err)?;
  if retired{Err("retired directory generation cannot accept results".into())}else{Ok(())}
 }
}

#[cfg(test)]mod prepared_commit_tests {
 use super::*;
 #[test]fn fg_retire_prepared_commit_failure_keeps_rows_cursor_and_quarantine(){
  let(c,root,_)=super::super::foreground_retirement_tests::setup(300);c.close_panel(1).unwrap();
  c.db.execute_batch("CREATE TABLE fg_commit_probe(parent INTEGER REFERENCES node(id) DEFERRABLE INITIALLY DEFERRED);CREATE TRIGGER fg_commit_fail AFTER DELETE ON node BEGIN INSERT INTO fg_commit_probe VALUES(-987654); END;").unwrap();
  let before=c.db.query_row("SELECT count(*) FROM node",[],|r|r.get::<_,i64>(0)).unwrap();
  let jobs_before={let s=c.foreground_retirement.borrow();assert!(!s.halted);s.jobs.clone()};
  let error=c.pump_foreground_retirement().unwrap_err();
  assert!(error.contains("FOREIGN KEY constraint failed"),"expected deferred FK commit failure, got: {error}");
  {let s=c.foreground_retirement.borrow();assert!(s.halted);assert_eq!(s.jobs,jobs_before);}
  assert_eq!(c.db.query_row("SELECT count(*) FROM node",[],|r|r.get::<_,i64>(0)).unwrap(),before);
  assert_eq!(c.db.query_row("SELECT count(*) FROM navigation_retiring WHERE root=?",[root.0],|r|r.get::<_,i64>(0)).unwrap(),1);
  assert_eq!(c.db.query_row("SELECT count(*) FROM fg_commit_probe",[],|r|r.get::<_,i64>(0)).unwrap(),0);
  assert!(c.db.is_autocommit());assert!(!c.foreground_retirement_pending());assert!(c.entry(root).is_ok());
  assert_eq!(c.db.query_row("SELECT count(*) FROM pragma_foreign_key_check",[],|r|r.get::<_,i64>(0)).unwrap(),0);
  let new=c.open_panel_entry(3,&sort_metadata_tests::entry(1,"E:/fg-retire-owned".into(),true)).unwrap();assert_ne!(new,root);
  assert_eq!(c.db.query_row("SELECT count(*) FROM pragma_foreign_key_check",[],|r|r.get::<_,i64>(0)).unwrap(),0);
 }
}

fn configured_enabled(explicit:Option<&std::ffi::OsStr>,product_default:bool)->bool {
    match explicit {Some(value)=>value=="1",None=>product_default}
}
#[cfg(test)]mod product_default_tests {
    use super::configured_enabled;
    use std::ffi::OsStr;
    #[test]fn product_default_and_explicit_safe_off_are_independent(){
        assert!(configured_enabled(None,true));
        assert!(!configured_enabled(None,false));
        assert!(!configured_enabled(Some(OsStr::new("0")),true));
        assert!(configured_enabled(Some(OsStr::new("1")),false));
        assert!(!configured_enabled(Some(OsStr::new("invalid")),true));
    }
}
