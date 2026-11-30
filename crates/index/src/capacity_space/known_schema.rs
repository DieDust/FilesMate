//! Policy inputs for FilesMate schema 5. Verify sqlite_schema against the bundled
//! schema before selecting these helpers; additional/unrecognized triggers need
//! explicit plans. These estimates work WITH actual VFS growth admission.
use super::*;
#[derive(Clone,Copy,Debug)]pub struct EncodedWork{
 pub rows:u64,
 /// Sum of all serialized bound columns/index keys; includes FTS name tokens.
 pub new_bytes:u64,
 /// SELECT/measure affected old rows under writer ownership before mutation.
 pub old_bytes:u64,
}
fn height(pages:u64)->u64{u64::from(64-pages.max(1).leading_zeros())+2}
/// One transaction contains <=128 entries. FTS can merge existing segments;
/// when dbstat-based segment allocation is unavailable, pass state.pages as a
/// safe conservative measurement of its current footprint (never max pages).
/// Two passes cover a policy allowance for old/new merge structures, not a
/// certified bound. VFS checks remain mandatory if the engine exceeds it.
pub fn entry_batch(s:DbState,w:EncodedWork,current_fts_pages:u64)->Result<Batch,Error>{
 if w.rows==0||w.rows>128||current_fts_pages>s.pages{return Err(Error::Invalid("entry batch/FTS footprint outside validated limits"))}
 Ok(Batch{rows:w.rows,encoded_new_bytes:w.new_bytes,encoded_old_bytes:w.old_bytes,
 index_trees:8,btree_height:height(s.pages),overflow_pages:0,
 fts_extra_pages:mul(current_fts_pages,2)?,wal_passes:2})
}
/// Range cleanup/maintenance is planned against CURRENT allocated pages,
/// including FTS shadow tables. Caller should still chunk deletions by rowid
/// into bounded transactions whenever root dirty/epoch semantics permit it.
pub fn range_maintenance(s:DbState,old_encoded_bytes:u64)->Result<Batch,Error>{
 Ok(Batch{rows:1,encoded_new_bytes:0,encoded_old_bytes:old_encoded_bytes,index_trees:8,
 btree_height:height(s.pages),overflow_pages:s.pages,fts_extra_pages:mul(s.pages,2)?,wal_passes:2})
}
/// R4 stage node and resolved tables share one physical OFF-journal database.
/// Include the encoded resolved path length (which can grow with ancestor depth).
/// Node writes affect table+node_parent; resolved writes affect its table.
pub fn mft_batch(s:DbState,w:EncodedWork,resolving:bool)->Result<Batch,Error>{
 if w.rows==0||w.rows>128{return Err(Error::Invalid("MFT batch must contain 1..128 measured rows"))}
 Ok(Batch{rows:w.rows,encoded_new_bytes:w.new_bytes,encoded_old_bytes:w.old_bytes,
 index_trees:if resolving{1}else{2},btree_height:height(s.pages),overflow_pages:0,fts_extra_pages:0,wal_passes:1})
}
#[cfg(test)]mod tests{
 use super::*;
 fn s()->DbState{DbState{page_size:4096,pages:100,freelist:0,main_file_bytes:409600,wal_file_bytes:0,shm_file_bytes:0,journal_file_bytes:0,journal:Journal::Wal}}
 #[test]fn entry_budget_tracks_actual_fts_footprint(){let w=EncodedWork{rows:1,new_bytes:200,old_bytes:100};let a=estimate(s(),entry_batch(s(),w,10).unwrap()).unwrap();let b=estimate(s(),entry_batch(s(),w,100).unwrap()).unwrap();assert!(b.wal_growth>a.wal_growth);}
 #[test]fn bounded_batches_enforced(){assert!(entry_batch(s(),EncodedWork{rows:129,new_bytes:1,old_bytes:0},0).is_err());}
 #[test]fn range_cost_tracks_allocated_pages(){let a=range_maintenance(s(),0).unwrap();let b=range_maintenance(DbState{pages:200,..s()},0).unwrap();assert_eq!(b.fts_extra_pages,2*a.fts_extra_pages);}
 #[test]fn mft_resolve_accounts_path_bytes(){let a=mft_batch(s(),EncodedWork{rows:1,new_bytes:100,old_bytes:0},true).unwrap();let b=mft_batch(s(),EncodedWork{rows:1,new_bytes:1000000,old_bytes:0},true).unwrap();assert!(estimate(s(),b).unwrap().main_growth>estimate(s(),a).unwrap().main_growth);}
}

/// Measured <=128-row range chunk inside one existing transaction. The caller
/// materializes IDs and byte counts under the same writer gate. No SQL parsing,
/// no full-database/FTS-footprint debit; VFS enforces real merge/spill allocations.
/// A zero-row match performs no mutation and needs no growth preflight.
pub fn measured_range(s:DbState,w:EncodedWork,program_temp:bool)->Result<Option<Batch>,Error>{
 if w.rows>128{return Err(Error::Invalid("measured range exceeds 128 rows"))}
 if w.rows==0{return if w.new_bytes==0&&w.old_bytes==0{Ok(None)}else{Err(Error::Invalid("zero rows with nonzero payload"))}}
 Ok(Some(Batch{rows:w.rows,encoded_new_bytes:w.new_bytes,encoded_old_bytes:w.old_bytes,
 index_trees:if program_temp{2}else{8},btree_height:height(s.pages),overflow_pages:0,
 fts_extra_pages:0,wal_passes:2}))
}
#[cfg(test)]mod measured_tests{
 use super::*;
 fn large()->DbState{DbState{page_size:4096,pages:262144,freelist:0,main_file_bytes:1073741824,wal_file_bytes:0,shm_file_bytes:32768,journal_file_bytes:0,journal:Journal::Wal}}
 #[test]fn zero_match_has_no_full_footprint_debit(){assert!(measured_range(large(),EncodedWork{rows:0,new_bytes:0,old_bytes:0},false).unwrap().is_none());}
 #[test]fn small_range_on_gib_database_fits_64m_growth(){let b=measured_range(large(),EncodedWork{rows:2,new_bytes:512,old_bytes:512},false).unwrap().unwrap();let e=estimate(large(),b).unwrap();assert!(e.main_growth+e.wal_growth+e.shm_growth<64*1024*1024);}
 #[test]fn range_chunk_bound_and_oversized_row(){assert!(measured_range(large(),EncodedWork{rows:129,new_bytes:0,old_bytes:0},false).is_err());assert!(measured_range(large(),EncodedWork{rows:1,new_bytes:0,old_bytes:1024*1024},false).unwrap().is_some());}
}
