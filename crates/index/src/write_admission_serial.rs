//! Revision candidate: no transferable permits and no outstanding byte ledger.
//! Every cache and MFT writer in this process MUST use global(). Each closure
//! performs one complete bounded SQL transaction; never send scan messages,
//! inspect user files, acquire another writer gate, or call this gate recursively
//! inside it. Measurements/planning happen before admission; capacity is sampled
//! immediately before SQL while holding the shared gate.
//! Not wired into production. Range writes and startup/maintenance remain pending.
use std::{collections::BTreeMap, sync::{Mutex, OnceLock}};
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Volume(pub String);
#[derive(Clone, Debug)]
pub struct Demand { pub volume: Volume, pub additional_peak: u64, pub floor: u64 }
#[derive(Clone, Copy, Debug)]
pub struct Sample { pub available: u64, pub existing_db: u64, pub existing_wal: u64, pub existing_temp: u64 }
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidPlan, Overflow, Sampling(String), Quarantined,
    Space { volume: Volume, available: u64, required: u64 },
    // Error does not assert that a COMMIT did or did not become durable.
    WriteOutcomeUnknown(String),
}
#[derive(Debug)]
pub enum GuardFailure<E>{Admission(Error),Write{error:E,unknown:bool}}
#[derive(Default)]
struct State { stopped: bool }
pub struct Coordinator { state: Mutex<State> }
impl Coordinator {
    #[cfg(test)]
    pub(super) fn isolated_test()->Self{Self{state:Mutex::new(State::default())}}
    pub fn global() -> &'static Self {
        static INSTANCE: OnceLock<Coordinator> = OnceLock::new();
        INSTANCE.get_or_init(|| Coordinator { state: Mutex::new(State::default()) })
    }
    /// A successful closure must mean COMMIT success or an explicitly verified
    /// non-writing completion. Every error after entry is treated as ambiguous:
    /// stop ALL subsequent guarded writes, including ones already waiting.
    /// Do not use is_autocommit() to turn Err into a recoverable success.
    pub fn write<T>(&self,demands:&[Demand],sample:impl FnMut(&Volume)->Result<Sample,String>,transaction:impl FnOnce()->Result<T,String>)->Result<T,Error> {
        self.classified(demands,sample,||transaction().map_err(|e|(e,true))).map_err(|e|match e {
            GuardFailure::Admission(e)=>e,
            GuardFailure::Write{error,..}=>Error::WriteOutcomeUnknown(error),
        })
    }
    /// Caller supplies native transaction failure and whether it is uncertain.
    /// false is allowed ONLY after explicit successful rollback (or no SQL).
    /// Lock covers sampling, SQL, and publication of the poisoned/healthy state.
    pub fn classified<T,E>(&self,demands:&[Demand],mut sample:impl FnMut(&Volume)->Result<Sample,String>,transaction:impl FnOnce()->Result<T,(E,bool)>)->Result<T,GuardFailure<E>> {
        let admission=|e|GuardFailure::Admission(e);
        if demands.is_empty(){return Err(admission(Error::InvalidPlan));}
        let mut grouped=BTreeMap::<Volume,(u64,u64)>::new();
        for d in demands {
            if d.volume.0.is_empty(){return Err(admission(Error::InvalidPlan));}
            let pair=grouped.entry(d.volume.clone()).or_default();
            pair.0=pair.0.checked_add(d.additional_peak).ok_or_else(||admission(Error::Overflow))?;
            pair.1=pair.1.max(d.floor);
        }
        let mut state=self.state.lock().map_err(|_|admission(Error::Quarantined))?;
        if state.stopped{return Err(admission(Error::Quarantined));}
        for (volume,(growth,floor)) in &grouped {
            let required=growth.checked_add(*floor).ok_or_else(||admission(Error::Overflow))?;
            let s=sample(volume).map_err(|e|admission(Error::Sampling(e)))?;
            s.existing_db.checked_add(s.existing_wal).and_then(|n|n.checked_add(s.existing_temp)).ok_or_else(||admission(Error::Overflow))?;
            if s.available<required{return Err(admission(Error::Space{volume:volume.clone(),available:s.available,required}));}
        }
        state.stopped=true;
        match transaction(){
            Ok(value)=>{state.stopped=false;Ok(value)},
            Err((error,unknown))=>{state.stopped=unknown;Err(GuardFailure::Write{error,unknown})},
        }
    }
    // No reset API. Close connections and restart the owning process; recovery
    // must validate durable dirty/epoch/checkpoint state before further writes.
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc,Barrier,atomic::{AtomicUsize,Ordering}};
    fn local()->Coordinator {Coordinator{state:Mutex::new(State::default())}}
    fn d(v:&str,n:u64)->Demand {Demand{volume:Volume(v.into()),additional_peak:n,floor:10}}
    fn s(free:u64)->Sample {Sample{available:free,existing_db:1000,existing_wal:500,existing_temp:200}}
    #[test]
    fn merged_volume_plan_counts_growth_once_and_floor_once(){
        let c=local();assert_eq!(c.write(&[d("A",20),d("A",30)], |_|Ok(s(60)),||Ok(7)),Ok(7));
    }
    #[test]
    fn exact_boundary_is_admitted_but_one_byte_less_is_not(){
        let c=local();assert!(matches!(c.write(&[d("A",20)], |_|Ok(s(29)),||Ok(())),Err(Error::Space{..})));
        assert_eq!(c.write(&[d("A",20)], |_|Ok(s(30)),||Ok(())),Ok(()));
    }
    #[test]
    fn second_transaction_uses_current_free_without_double_charging_committed_growth(){
        let c=local();assert_eq!(c.write(&[d("A",60)], |_|Ok(s(100)),||Ok(())),Ok(()));
        // First transaction ended after actually consuming 50 of its estimate 60.
        // The next sample is 50, and only B growth 20 + floor 10 is required.
        assert_eq!(c.write(&[d("A",20)], |_|Ok(Sample{available:50,existing_db:1050,..s(50)}),||Ok(())),Ok(()));
    }
    #[test]
    fn failed_multivolume_admission_never_starts_sql(){
        let c=local();let mut called=false;
        assert!(c.write(&[d("A",20),d("B",30)], |v|Ok(s(if v.0=="A"{30}else{39})),||{called=true;Ok(())}).is_err());
        assert!(!called);
    }
    #[test]
    fn ambiguous_commit_stops_even_when_data_appears_committed(){
        let c=local();let durable=AtomicUsize::new(0);
        let first:Result<(),_>=c.write(&[d("A",1)], |_|Ok(s(11)),||{durable.store(1,Ordering::SeqCst);Err("injected error AFTER commit".into())});
        assert!(matches!(first,Err(Error::WriteOutcomeUnknown(_))));assert_eq!(durable.load(Ordering::SeqCst),1);
        assert_eq!(c.write(&[d("A",1)], |_|Ok(s(11)),||{durable.store(2,Ordering::SeqCst);Ok(())}),Err(Error::Quarantined));
        assert_eq!(durable.load(Ordering::SeqCst),1);
    }
    #[test]
    fn waiting_writer_cannot_execute_after_first_writer_fails(){
        let c=Arc::new(local());let started=Arc::new(Barrier::new(2));
        let calls=Arc::new(AtomicUsize::new(0));
        let worker=c.clone();let sync=started.clone();
        let a=std::thread::spawn(move||worker.write(&[d("A",1)], |_|Ok(s(11)),||{sync.wait();Err::<(),_>("unknown".into())}));
        started.wait();let worker=c.clone();let observed=calls.clone();
        let b=std::thread::spawn(move||worker.write(&[d("A",1)], |_|Ok(s(11)),||{observed.fetch_add(1,Ordering::SeqCst);Ok(())}));
        assert!(matches!(a.join().unwrap(),Err(Error::WriteOutcomeUnknown(_))));
        assert_eq!(b.join().unwrap(),Err(Error::Quarantined));assert_eq!(calls.load(Ordering::SeqCst),0);
    }
    #[test]
    fn panic_stops_waiting_and_future_writers(){
        let c=local();let _=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
            let _:Result<(),Error>=c.write(&[d("A",1)], |_|Ok(s(11)),||panic!("injected panic"));
        }));
        assert_eq!(c.write(&[d("A",1)], |_|Ok(s(11)),||Ok(())),Err(Error::Quarantined));
    }
    #[test]
    fn sampling_and_overflow_fail_before_sql(){
        let c=local();assert!(matches!(c.write(&[d("A",1)], |_|Err("unavailable".into()),||Ok(())),Err(Error::Sampling(_))));
        assert_eq!(c.write(&[d("A",u64::MAX)], |_|Ok(s(u64::MAX)),||Ok(())),Err(Error::Overflow));
    }
    #[test]
    fn production_global_is_shared_across_cache_callers(){
        assert!(std::ptr::eq(Coordinator::global(),Coordinator::global()));
    }
}

#[cfg(test)]
mod classified_tests {
    use super::*;
    fn c()->Coordinator{Coordinator{state:Mutex::new(State::default())}}
    fn demands()->[Demand;1]{[Demand{volume:Volume("same-volume".into()),additional_peak:20,floor:10}]}
    fn sample(_: &Volume)->Result<Sample,String>{Ok(Sample{available:30,existing_db:0,existing_wal:0,existing_temp:0})}
    #[test]
    fn confirmed_rollback_preserves_native_error_and_allows_next_transaction(){
        let c=c();let first:Result<(),_>=c.classified(&demands(),sample,||Err((13i32,false)));
        assert!(matches!(first,Err(GuardFailure::Write{error:13,unknown:false})));
        assert!(c.classified(&demands(),sample,||Ok::<_,(i32,bool)>(())).is_ok());
    }
    #[test]
    fn unknown_commit_preserves_native_error_and_blocks_second_cache(){
        let c=c();let first:Result<(),_>=c.classified(&demands(),sample,||Err((10i32,true)));
        assert!(matches!(first,Err(GuardFailure::Write{error:10,unknown:true})));
        let mut called=false;
        let second=c.classified(&demands(),sample,||{called=true;Ok::<_,(i32,bool)>(())});
        assert!(matches!(second,Err(GuardFailure::Admission(Error::Quarantined))));assert!(!called);
    }
}
