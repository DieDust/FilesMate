//! Explicit allocation-location plan; no hidden default TEMP volume.
//! Caller must resolve and revalidate each path to stable volume identity.
//! Estimates are admission policy, not a VFS-enforced bound or disk reservation.
use super::write_admission_serial::{Demand,Volume};
use std::collections::{BTreeMap,BTreeSet};
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
pub enum Kind{Main,Wal,Shm,RollbackJournal,Temp,MftStage,MftResolve}
#[derive(Clone,Debug)]
pub struct Allocation{pub path:String,pub volume:Volume,pub kind:Kind,pub additional_peak:u64}
#[derive(Debug,PartialEq,Eq)]
pub enum PlanError{Empty,UnmappedPath,DuplicatePath,Overflow}
pub fn demands(allocations:&[Allocation],floor:u64)->Result<Vec<Demand>,PlanError>{
    if allocations.is_empty(){return Err(PlanError::Empty);}
    let mut seen=BTreeSet::new();let mut volumes=BTreeMap::<Volume,u64>::new();
    for a in allocations{
        if a.path.is_empty()||a.volume.0.is_empty(){return Err(PlanError::UnmappedPath);}
        // A canonical path must be listed once; do not merge contradictory plans.
        if !seen.insert(a.path.clone()){return Err(PlanError::DuplicatePath);}
        let total=volumes.entry(a.volume.clone()).or_default();
        *total=total.checked_add(a.additional_peak).ok_or(PlanError::Overflow)?;
    }
    volumes.into_iter().map(|(volume,additional_peak)|{
        additional_peak.checked_add(floor).ok_or(PlanError::Overflow)?;
        Ok(Demand{volume,additional_peak,floor})
    }).collect()
}
#[cfg(test)] mod tests{
    use super::*;
    fn a(p:&str,v:&str,k:Kind,n:u64)->Allocation{Allocation{path:p.into(),volume:Volume(v.into()),kind:k,additional_peak:n}}
    #[test] fn all_same_volume_coalesce_without_existing_byte_debit(){
        let plan=demands(&[a("db","A",Kind::Main,10),a("wal","A",Kind::Wal,20),a("temp","A",Kind::Temp,30)],7).unwrap();
        assert_eq!(plan.len(),1);assert_eq!(plan[0].additional_peak,60);assert_eq!(plan[0].floor,7);
    }
    #[test] fn stage_resolve_temp_and_main_on_distinct_volumes(){
        let plan=demands(&[a("db","A",Kind::Main,10),a("stage","B",Kind::MftStage,20),a("resolve","B",Kind::MftResolve,30),a("temp","C",Kind::Temp,40)],7).unwrap();
        assert_eq!(plan.iter().map(|d|d.additional_peak).collect::<Vec<_>>(),vec![10,50,40]);
    }
    #[test] fn duplicate_path_or_unmapped_path_never_admitted(){
        assert_eq!(demands(&[a("db","A",Kind::Main,10),a("db","B",Kind::Wal,20)],7).unwrap_err(),PlanError::DuplicatePath);
        assert_eq!(demands(&[a("db","",Kind::Main,10)],7).unwrap_err(),PlanError::UnmappedPath);
    }
    #[test] fn peak_or_floor_overflow_is_rejected(){
        assert_eq!(demands(&[a("db","A",Kind::Main,u64::MAX)],1).unwrap_err(),PlanError::Overflow);
    }
}
