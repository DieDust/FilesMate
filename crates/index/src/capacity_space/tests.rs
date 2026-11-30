use super::*;
const FLOOR:u64=64*1024*1024;
fn state()->DbState{DbState{page_size:4096,pages:100,freelist:0,main_file_bytes:409600,wal_file_bytes:0,shm_file_bytes:0,journal_file_bytes:0,journal:Journal::Wal}}
fn batch()->Batch{Batch{rows:1,encoded_new_bytes:128,encoded_old_bytes:0,index_trees:3,btree_height:2,overflow_pages:0,fts_extra_pages:0,wal_passes:2}}
#[test]fn batch_work_drives_growth(){let small=estimate(state(),batch()).unwrap();let large=estimate(state(),Batch{rows:128,..batch()}).unwrap();assert!(large.main_growth>small.main_growth);assert!(large.wal_growth>small.wal_growth);}
#[test]fn freelist_reused_but_wal_still_writes(){let a=estimate(DbState{freelist:99,..state()},batch()).unwrap();assert_eq!(a.main_growth,0);assert!(a.wal_growth>0);}
#[test]fn checkpoint_backlog_requires_main_space(){let a=estimate(DbState{main_file_bytes:0,freelist:99,..state()},batch()).unwrap();assert_eq!(a.main_growth,409600);}
#[test]fn existing_wal_does_not_cancel_append(){let a=estimate(state(),batch()).unwrap();let b=estimate(DbState{wal_file_bytes:10000000,..state()},batch()).unwrap();assert_eq!(a.wal_growth,b.wal_growth+32);}
#[test]fn invalid_or_overflow_work_rejected(){assert!(estimate(state(),Batch{rows:u64::MAX,..batch()}).is_err());assert!(estimate(state(),Batch{rows:0,..batch()}).is_err());assert!(estimate(DbState{freelist:101,..state()},batch()).is_err());}
#[test]fn old_payload_and_fts_are_charged(){let a=estimate(state(),batch()).unwrap();let b=estimate(state(),Batch{encoded_old_bytes:1000000,fts_extra_pages:50,..batch()}).unwrap();assert!(b.dirty_pages>a.dirty_pages+50);}
#[test]fn rollback_has_journal_recovery_allowance(){let a=estimate(DbState{journal:Journal::Rollback,..state()},batch()).unwrap();assert!(a.journal_growth>=65536);assert_eq!(a.wal_growth,0);}
#[test]fn huge_wal_increases_shm(){let a=estimate(DbState{wal_file_bytes:40*1024*1024,..state()},batch()).unwrap();assert!(a.shm_growth>32768);}
struct Fake{free:BTreeMap<Volume,u64>,redirect:bool}
impl Sampler for Fake {
 fn bind(&mut self,p:&Path)->Result<Binding,Error>{let text=p.to_str().unwrap();let v=if self.redirect{"changed"}else{text.split('/').next().unwrap()};Ok(Binding{volume:Volume(v.into()),canonical:p.into()})}
 fn available(&mut self,v:&Volume)->Result<u64,Error>{self.free.get(v).copied().ok_or(Error::Invalid("missing volume"))}
}
fn fake()->Fake{Fake{free:[(Volume("A".into()),FLOOR+30),(Volume("B".into()),FLOOR+40)].into(),redirect:false}}
fn a(p:&str,n:u64)->Allocation{Allocation{path:p.into(),kind:Kind::Main,additional_peak:n}}
#[test]fn coalesces_same_volume_floor_once(){let mut f=fake();let p=plan(&mut f,vec![a("A/db",10),a("A/wal",20)],TempPlan::Verified(vec![]),FLOOR).unwrap();assert_eq!(p.demands.len(),1);p.revalidate_and_sample(&mut f).unwrap();}
#[test]fn one_insufficient_rejects_whole_operation(){let mut f=fake();let p=plan(&mut f,vec![a("A/db",30),a("B/stage",41)],TempPlan::Verified(vec![]),FLOOR).unwrap();assert!(matches!(p.revalidate_and_sample(&mut f),Err(Error::Space{..})));assert_eq!(f.free[&Volume("A".into())],FLOOR+30);}
#[test]fn remapping_rejects_before_write(){let mut f=fake();let p=plan(&mut f,vec![a("A/db",1)],TempPlan::Verified(vec![]),FLOOR).unwrap();f.redirect=true;assert!(matches!(p.revalidate_and_sample(&mut f),Err(Error::IdentityChanged(_))));}
#[test]fn actual_temp_required(){assert!(matches!(plan(&mut fake(),vec![a("A/db",1)],TempPlan::Unresolved,FLOOR),Err(Error::UnsupportedTemp)));}
#[test]fn duplicate_physical_path_rejected(){assert!(matches!(plan(&mut fake(),vec![a("A/stage",1),a("A/stage",2)],TempPlan::Verified(vec![]),FLOOR),Err(Error::DuplicateFile(_))));}
#[test]fn temp_on_third_volume_is_not_ignored(){let p=plan(&mut fake(),vec![a("A/db",1)],TempPlan::Verified(vec![a("C/temp",1)]),FLOOR).unwrap();assert!(p.revalidate_and_sample(&mut fake()).is_err());}
#[test]fn repeated_calls_use_current_free_without_ledger(){let mut f=fake();let p=plan(&mut f,vec![a("A/db",20)],TempPlan::Verified(vec![]),FLOOR).unwrap();p.revalidate_and_sample(&mut f).unwrap();f.free.insert(Volume("A".into()),FLOOR+19);assert!(p.revalidate_and_sample(&mut f).is_err());}
#[test]fn sidecar_suffix_preserves_db_extension(){let a=db_allocations(Path::new("A/index.sqlite"),Kind::Main,estimate(state(),batch()).unwrap(),Journal::Wal);assert_eq!(a[1].path,Path::new("A/index.sqlite-wal"));}
