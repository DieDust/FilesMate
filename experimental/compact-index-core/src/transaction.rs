//! Explicit transaction outcomes. Unknown means retain files and stop, never retry.
use super::{Connection,Error,Result,TransactionBehavior};

#[cfg(feature="guarded")]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum TransactionEnd { NotStarted, RolledBack, Unknown }
#[cfg(feature="guarded")]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum TransactionPhase { Begin, Body, Commit }
#[cfg(feature="guarded")]
#[derive(Debug)]
pub struct TransactionFailure {
    pub phase:TransactionPhase,
    pub end:TransactionEnd,
    /// Original typed domain error or native SQLite extended error.
    pub primary:Box<Error>,
    pub rollback:Option<rusqlite::Error>,
    /// Native record captured before rollback, never inferred from autocommit.
    pub native:Option<fm_guarded_sql::Failure>,
}
#[cfg(feature="guarded")]
fn failure(phase:TransactionPhase,end:TransactionEnd,primary:Error,rollback:Option<rusqlite::Error>,native:Option<fm_guarded_sql::Failure>)->Error {
    Error::Transaction(Box::new(TransactionFailure{phase,end,primary:Box::new(primary),rollback,native}))
}
#[cfg(not(feature="guarded"))]
pub(super) fn run<T>(db:&mut Connection,write:bool,body:impl FnOnce(&Connection)->Result<T>)->Result<T>{
    let tx=db.transaction_with_behavior(if write {TransactionBehavior::Immediate}else{TransactionBehavior::Deferred})?;
    match body(&tx) {
        Ok(value)=>{tx.commit()?;Ok(value)},
        Err(primary)=>{tx.rollback()?;Err(primary)},
    }
}
#[cfg(feature="guarded")]
pub(super) fn run<T>(db:&mut Connection,write:bool,body:impl FnOnce(&Connection)->Result<T>)->Result<T>{
    let tx=match db.unchecked_transaction_with_behavior(if write{TransactionBehavior::Immediate}else{TransactionBehavior::Deferred}) {
        Ok(tx)=>tx,
        Err(e)=>{
            let native=db.last_failure();
            let end=if !db.must_close() && native.as_ref().is_some_and(|f|f.phase==fm_guarded_sql::Phase::Admission && f.end==fm_guarded_sql::End::NotStarted) {TransactionEnd::NotStarted}else{TransactionEnd::Unknown};
            return Err(failure(TransactionPhase::Begin,end,Error::Sql(e),None,native));
        }
    };
    match body(&tx) {
        Ok(value)=>match tx.commit() {
            Ok(())=>Ok(value),
            Err(e)=>Err(failure(TransactionPhase::Commit,TransactionEnd::Unknown,Error::Sql(e),None,db.last_failure())),
        },
        Err(primary)=>{
            // A domain validation error has no new native failure record.
            let native=if matches!(&primary,Error::Sql(_) | Error::Cancelled(Some(_))){db.last_failure()}else{None};
            if db.must_close() {
                drop(tx); // Guard deliberately performs no cleanup SQL when quarantined.
                return Err(failure(TransactionPhase::Body,TransactionEnd::Unknown,primary,None,native));
            }
            match tx.rollback() {
                Ok(())=>Err(failure(TransactionPhase::Body,TransactionEnd::RolledBack,primary,None,native)),
                Err(e)=>Err(failure(TransactionPhase::Body,TransactionEnd::Unknown,primary,Some(e),native)),
            }
        }
    }
}
