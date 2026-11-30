use super::*;
use fm_contracts::{Cancel,LoadState};
use std::{sync::mpsc::{self,Receiver,TryRecvError},thread::JoinHandle,time::{Duration,Instant}};
const REFRESH_INTERVAL:Duration=Duration::from_secs(300);
const MAX_SNAPSHOT_AGE:Duration=REFRESH_INTERVAL.saturating_mul(2);
pub(crate) struct Worker {
    ids:Ids,
    job:Option<(Receiver<Report>,JoinHandle<()>,Cancel)>,
    last:Option<Instant>,
    refresh_pending:bool,
    ready:bool,
    incomplete:bool,
    issues:usize,
    diagnostics:Vec<(String,String)>,
    // Origin of current diagnostic payload; a newer in-flight attempt must not
    // relabel older retained-report failures as its own failures.
    diagnostics_generation:u64,
    generation:u64,
    // Row snapshot identity is not the most recent attempt/status generation.
    published_generation:Option<u64>,
    published_at:Option<Instant>,
    // At most one bounded latest report, not a union of older generations.
    pending_incomplete:Option<(u64,Report)>,
    pending_retry_at:Option<Instant>,
    snapshot_notice:Option<&'static str>,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refresh_requested_during_a_job_survives_publication() {
        let db=Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE entry(id INTEGER PRIMARY KEY,path BLOB,parent BLOB,root BLOB,epoch INTEGER,json TEXT,namekey TEXT,pathkey TEXT,scopepath TEXT,ext TEXT,dir INTEGER,size INTEGER,modified INTEGER,identity TEXT,refresh INTEGER,pathtext TEXT);CREATE TABLE roots(path BLOB,epoch INTEGER);").unwrap();
        install(&db).unwrap();
        let (tx,rx)=mpsc::sync_channel(1);
        tx.send(Report::default()).unwrap();
        let job=std::thread::spawn(||{});
        let mut worker=Worker::default();worker.job=Some((rx,job,Cancel::default()));
        worker.refresh();assert!(worker.tick(&db,false));
        assert!(worker.ready);assert!(worker.refresh_pending);assert!(worker.job.is_none());
    }
    #[test]
    fn spawn_or_source_failure_is_partial_and_cancellation_stays_cancelled() {
        let mut worker=Worker::default();worker.incomplete=true;worker.issues=1;worker.last=Some(Instant::now());
        assert!(matches!(worker.state(LoadState::Empty,0,true,0).0,LoadState::Partial(_)));
        assert!(matches!(worker.state(LoadState::Cancelled,0,true,0).0,LoadState::Cancelled));
    }
}
impl Default for Worker {
    fn default()->Self { Self {ids:Ids::default(),job:None,last:None,refresh_pending:false,ready:false,incomplete:false,issues:0,diagnostics:Vec::new(),diagnostics_generation:0,generation:0,published_generation:None,published_at:None,pending_incomplete:None,pending_retry_at:None,snapshot_notice:None} }
}
impl Drop for Worker { fn drop(&mut self) { self.pending_incomplete=None;self.pending_retry_at=None;if let Some((_,_,cancel))=&self.job {cancel.cancel();} } }
impl Worker {
    pub(crate) fn refresh(&mut self) {self.refresh_pending=true;}
    /// At most one worker per index actor; results are published only on its owner.
    pub(crate) fn tick(&mut self,db:&Connection,active:bool)->bool {
        self.tick_with_clock(db,active,Instant::now)
    }
    fn tick_with_clock(&mut self,db:&Connection,active:bool,now:impl Fn()->Instant)->bool {
        let mut changed=false;
        let received=self.job.as_ref().map(|(rx,_,_)|rx.try_recv());
        if let Some(result)=received {
            match result {
                Err(TryRecvError::Empty)=>{},
                result=>{
                    let cancelled=self.job.as_ref().is_some_and(|(_,_,cancel)|cancel.is_cancelled());
                    if let Some((_,job,_))=self.job.take() {if job.is_finished(){let _=job.join();}}
                    self.last=Some(now());
                    let mut report=match result {Ok(r)=>r,_=>{let mut r=Report::default();r.scan_issue("Program discovery worker stopped");r}};
                    if cancelled {report.scan_issue("Program discovery cancelled");}
                    self.issues=report.issues.len();self.incomplete=report.incomplete||report.scan_incomplete;
                    self.diagnostics_generation=self.generation;
                    self.diagnostics=report.issues.iter().take(16).map(|s|("issue".into(),s.clone()))
                        .chain(report.notes.iter().take(16).map(|s|("note".into(),s.clone()))).collect();
                    let age=self.published_at.map(|at|now().saturating_duration_since(at));
                    let retain=report.scan_incomplete && self.ready && age.is_some_and(|age|age<MAX_SNAPSHOT_AGE);
                    let expired=report.scan_incomplete && self.ready && age.is_some_and(|age|age>=MAX_SNAPSHOT_AGE);
                    if cancelled {
                        // A stopped job cannot seed a later expiry publication.
                        self.pending_incomplete=None;self.pending_retry_at=None;
                        self.snapshot_note("snapshot_cancelled_no_publication",age);
                    } else if retain {
                        self.snapshot_note("snapshot_retained",age);
                        self.pending_incomplete=Some((self.generation,report));
                        self.pending_retry_at=None;
                    } else {
                        match replace(db,&mut self.ids,&report) {
                            Ok(())=>{
                                self.ready=true;
                                self.published_generation=Some(self.generation);
                                // Only an actually committed row snapshot starts a new age.
                                self.published_at=Some(now());self.snapshot_notice=None;
                                self.pending_incomplete=None;self.pending_retry_at=None;
                                if expired {self.snapshot_note("snapshot_expired_partial_replacement",age);}
                            },
                            Err(error)=>{
                                self.incomplete=true;self.issues+=1;
                                self.push_diagnostic("issue",serde_json::json!({"source":"ProgramCatalog","stage":"publish","kind":"publication_failed","message":error,"attempt_generation":self.generation,"snapshot_generation":self.published_generation}).to_string());
                                // A failed authoritative replacement cannot discard usable pending
                                // coverage, renew row age, or clear the retained-row notice.
                                if report.scan_incomplete {self.pending_incomplete=Some((self.generation,report));}
                                if self.pending_incomplete.is_some() {self.pending_retry_at=Some(now()+REFRESH_INTERVAL);}
                                if self.snapshot_notice==Some("PROGRAM_CATALOG_RETAINED") {self.snapshot_note("snapshot_retained",age);}
                            }
                        }
                    }
                    if db.must_close() { return true; }
                    if let Err(error)=super::diagnostics::retain(db,self.diagnostics_generation,&self.diagnostics){
                        self.incomplete=true;self.issues+=1;
                        // Preserve this error in memory even if SQLite itself cannot retain it.
                        self.push_diagnostic("issue",serde_json::json!({"source":"ProgramCatalog","stage":"diagnostic_publish","kind":"publication_failed","message":error}).to_string());
                    }
                    changed=true;
                }
            }
        }
        // Expiry is driven by actor ticks, not delayed until the next 300 s scan.
        if db.must_close() { return true; }
        changed|=self.expire_pending_snapshot(db,&now);
        if db.must_close() { return true; }
        if active && self.job.is_none() && (self.refresh_pending || self.last.is_none_or(|at|now().saturating_duration_since(at)>=REFRESH_INTERVAL)) {
            self.refresh_pending=false;self.generation=self.generation.wrapping_add(1);
            let (paths,limited)=indexed(db);
            let (tx,rx)=mpsc::sync_channel(1);let cancel=Cancel::default();let work_cancel=cancel.clone();
            match std::thread::Builder::new().name("program-catalog".into()).spawn(move|| {
                // Unit actor tests stay synthetic; never discover user programs.
                #[cfg(test)] let mut report={let _=(work_cancel,paths);Report::default()};
                #[cfg(not(test))] let mut report=fm_platform_windows::program_catalog::discover(&work_cancel,paths);
                if limited {report.scan_issue("Indexed program overlay exceeded its budget; unexamined rows remain separate");}
                let _=tx.send(report);
            }) {
                Ok(job)=>self.job=Some((rx,job,cancel)),
                Err(error)=>{
                    self.incomplete=true;self.issues=1;self.last=Some(now());self.diagnostics_generation=self.generation;
                    self.diagnostics=vec![("issue".into(),serde_json::json!({"source":"ProgramCatalog","stage":"spawn","kind":"worker_spawn_failed","raw_os_error":error.raw_os_error(),"message":error.to_string()}).to_string())];
                    let mut report=Report::default();report.scan_issue(self.diagnostics[0].1.clone());
                    self.pending_incomplete=Some((self.generation,report));self.pending_retry_at=None;
                    if self.ready {self.snapshot_note("snapshot_retained",self.published_at.map(|at|now().saturating_duration_since(at)));}
                    let _=super::diagnostics::retain(db,self.diagnostics_generation,&self.diagnostics);
                }
            }
            changed=true;
        }
        changed
    }
    fn expire_pending_snapshot(&mut self,db:&Connection,now:&impl Fn()->Instant)->bool {
        let at=now();
        if !self.ready || !self.published_at.is_some_and(|published|at.saturating_duration_since(published)>=MAX_SNAPSHOT_AGE)
            || self.pending_retry_at.is_some_and(|retry|at<retry) {return false;}
        let Some((generation,report))=self.pending_incomplete.take() else {return false;};
        let age=self.published_at.map(|published|at.saturating_duration_since(published));
        self.incomplete=true;
        match replace(db,&mut self.ids,&report) {
            Ok(())=>{
                self.published_generation=Some(generation);
                self.published_at=Some(now());self.pending_retry_at=None;
                self.snapshot_note("snapshot_expired_partial_replacement",age);
            },
            Err(error)=>{
                self.issues+=1;
                self.push_diagnostic("issue",serde_json::json!({"source":"ProgramCatalog","stage":"publish","kind":"publication_failed","message":error,"attempt_generation":self.generation,"snapshot_generation":self.published_generation}).to_string());
                self.pending_incomplete=Some((generation,report));self.pending_retry_at=Some(now()+REFRESH_INTERVAL);
            }
        }
        if db.must_close() { return true; }
        if let Err(error)=super::diagnostics::retain(db,self.diagnostics_generation,&self.diagnostics) {
            self.issues+=1;
            self.push_diagnostic("issue",serde_json::json!({"source":"ProgramCatalog","stage":"diagnostic_publish","kind":"publication_failed","message":error}).to_string());
        }
        true
    }
    fn push_diagnostic(&mut self,severity:&str,detail:String) {
        // Retain original issues before optional notes if an internal status/error
        // needs the last bounded diagnostic slot.
        if self.diagnostics.len()>=33 {
            if let Some(at)=self.diagnostics.iter().rposition(|(severity,_)|severity=="note") {self.diagnostics.remove(at);} else {self.diagnostics.pop();}
        }
        self.diagnostics.push((severity.into(),detail));
    }
    fn snapshot_note(&mut self,kind:&str,age:Option<Duration>) {
        self.snapshot_notice=match kind {
            "snapshot_retained"=>Some("PROGRAM_CATALOG_RETAINED"),
            "snapshot_expired_partial_replacement"=>Some("PROGRAM_CATALOG_EXPIRED_PARTIAL"),
            _=>None,
        };
        // Supersede the prior snapshot status, without erasing source failures.
        self.diagnostics.retain(|(severity,detail)|severity!="note" || !serde_json::from_str::<serde_json::Value>(detail).ok().is_some_and(|v|v.get("source").and_then(|v|v.as_str())==Some("ProgramCatalog") && v.get("stage").and_then(|v|v.as_str())==Some("snapshot")));
        self.push_diagnostic("note",serde_json::json!({"source":"ProgramCatalog","stage":"snapshot","kind":kind,
            "attempt_generation":self.generation,"snapshot_generation":self.published_generation,
            "previous_snapshot_age_ms":age.map(|v|v.as_millis().min(u64::MAX as u128) as u64),
            "coverage":"incomplete_not_deletion_proof"}).to_string());
    }
    pub(crate) fn state(&self,old:LoadState,issues:usize,only_catalog:bool,total:usize)->(LoadState,usize) {
        if matches!(old,LoadState::Cancelled) {return(old,issues);}
        // Application-only views do not depend on file roots. For combined views,
        // an older-snapshot notice must not hide a more serious file-source error.
        if !only_catalog && (matches!(&old,LoadState::Failed(_))
            || (self.snapshot_notice.is_some() && matches!(&old,LoadState::Partial(_)))) {
            return(old,issues+self.issues);
        }
        if self.job.is_some() || (!self.ready && !self.incomplete) {
            return(LoadState::Partial("PROGRAM_CATALOG_LOADING".into()),issues+self.issues);
        }
        if self.incomplete {return(LoadState::Partial(self.snapshot_notice.unwrap_or("PROGRAM_CATALOG_INCOMPLETE").into()),issues+self.issues);}
        if only_catalog {return(if total==0 {LoadState::Empty}else{LoadState::Complete},self.issues);}
        (old,issues+self.issues)
    }
}

// Feed a synthetic report through the actual receive/publication path in tests.
// This never invokes discovery or reads the machine's program sources.
#[cfg(test)]
impl Worker {
    pub(crate) fn publish_test_report(&mut self, db: &Connection, report: Report) {
        self.publish_test_report_at(db,report,Instant::now());
    }
    pub(crate) fn publish_test_report_at(&mut self, db:&Connection, report:Report, at:Instant) {
        assert!(self.job.is_none());
        self.generation=self.generation.wrapping_add(1);
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(report).unwrap();
        self.job = Some((rx, std::thread::spawn(|| {}), Cancel::default()));
        assert!(self.tick_with_clock(db, false, ||at));
        assert!(self.ready);
        assert!(self.job.is_none());
    }
    pub(crate) fn tick_test_at(&mut self,db:&Connection,at:Instant)->bool {self.tick_with_clock(db,false,||at)}
    pub(crate) fn snapshot_grace_for_test()->Duration {MAX_SNAPSHOT_AGE}
}

#[cfg(test)]
#[path="worker_coverage_tests.rs"]
mod coverage_tests;

#[cfg(test)]
#[path="worker_publication_regression.rs"]
mod publication_regression;
