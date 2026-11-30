//! Preserve transaction stage and SQLite error codes; idle is not commit evidence.
use crate::guarded_sql::{Connection,Transaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase { Begin, Dml, Commit }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End { NotStarted, Committed, RolledBack, Unknown }
#[derive(Debug)]
pub struct Failure {
    pub phase: Phase,
    pub end: End,
    pub primary: rusqlite::Error,
    pub rollback: Option<rusqlite::Error>,
}
impl Failure {
    pub fn sqlite_extended_code(&self)->Option<i32>{
        match &self.primary { rusqlite::Error::SqliteFailure(e,_)=>Some(e.extended_code),_=>None }
    }
    pub fn must_close(&self)->bool { self.end==End::Unknown }
}
impl std::fmt::Display for Failure {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        write!(f,"索引写入失败：阶段 {:?}，SQLite 扩展错误码 {:?}；{}；{}",self.phase,self.sqlite_extended_code(),
            match self.end { End::Unknown=>"提交结果未知，停止写入；请重启应用核验恢复", End::NotStarted=>"写入尚未开始", End::RolledBack=>"已显式确认本批回滚", End::Committed=>"提交已确认" },self.primary)?;
        if let Some(error)=&self.rollback { write!(f,"；回滚错误：{error}")?; }
        Ok(())
    }
}
pub fn batch<'c>(db:&'c mut Connection,body:impl FnOnce(&Transaction<'c>)->rusqlite::Result<()>)->Result<End,Failure>{
    batch_with_commit(db,body,|tx|tx.commit())
}
pub(super) fn batch_with_commit<'c>(db:&'c mut Connection,body:impl FnOnce(&Transaction<'c>)->rusqlite::Result<()>,commit:impl FnOnce(Transaction<'c>)->rusqlite::Result<()>)->Result<End,Failure>{
    // Admission rejection happened before BEGIN; native BEGIN failure remains
    // Unknown. This uses the retained phase, never SQLite's idle bit.
    let tx=db.unchecked_transaction().map_err(|primary| {
        let end=if !db.must_close() && db.last_failure().is_some_and(|f|f.phase==crate::guarded_sql::Phase::Admission&&f.end==crate::guarded_sql::End::NotStarted) {End::NotStarted}else{End::Unknown};
        Failure{phase:Phase::Begin,end,primary,rollback:None}
    })?;
    if let Err(primary)=body(&tx) {
        return match tx.rollback() {
            Ok(())=>Err(Failure{phase:Phase::Dml,end:End::RolledBack,primary,rollback:None}),
            Err(rollback)=>Err(Failure{phase:Phase::Dml,end:End::Unknown,primary,rollback:Some(rollback)}),
        };
    }
    commit(tx).map(|()|End::Committed).map_err(|primary|Failure{phase:Phase::Commit,end:End::Unknown,primary,rollback:None})
}
#[cfg(test)]
mod tests {
    use super::*;
    fn io_error()->rusqlite::Error {rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(10),Some("injected commit boundary error".into()))}
    fn db()->Connection {
        let db=Connection::open_in_memory().unwrap();db.execute_batch("CREATE TABLE p(x); INSERT INTO p VALUES(1);").unwrap();db
    }
    #[test]
    fn committed_but_reported_error_is_unknown_even_when_idle(){
        let mut db=db();
        let failure=batch_with_commit(&mut db,|tx|{tx.execute("INSERT INTO p VALUES(2)",[])?;Ok(())},|tx|{tx.commit()?;Err(io_error())}).unwrap_err();
        assert_eq!(failure.phase,Phase::Commit);assert!(failure.must_close());assert_eq!(failure.sqlite_extended_code(),Some(10));
        assert!(db.is_autocommit());assert_eq!(db.query_row("SELECT count(*) FROM p",[],|r|r.get::<_,i64>(0)).unwrap(),2);
    }
    #[test]
    fn uncommitted_but_reported_error_is_unknown_even_when_idle(){
        let mut db=db();
        let failure=batch_with_commit(&mut db,|tx|{tx.execute("INSERT INTO p VALUES(2)",[])?;Ok(())},|tx|{tx.rollback()?;Err(io_error())}).unwrap_err();
        assert_eq!(failure.phase,Phase::Commit);assert!(failure.must_close());assert_eq!(failure.sqlite_extended_code(),Some(10));
        assert!(db.is_autocommit());assert_eq!(db.query_row("SELECT count(*) FROM p",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }
    #[test]
    fn dml_failure_requires_successful_explicit_rollback(){
        let mut db=db();
        let failure=batch(&mut db,|tx|{tx.execute("INSERT INTO p VALUES(2)",[])?;Err(io_error())}).unwrap_err();
        assert_eq!(failure.phase,Phase::Dml);assert_eq!(failure.end,End::RolledBack);assert!(!failure.must_close());
        assert_eq!(db.query_row("SELECT count(*) FROM p",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }
    #[test]
    fn successful_commit_returns_success(){
        let mut db=db();batch(&mut db,|tx|{tx.execute("INSERT INTO p VALUES(2)",[])?;Ok(())}).unwrap();
        assert_eq!(db.query_row("SELECT count(*) FROM p",[],|r|r.get::<_,i64>(0)).unwrap(),2);
    }
}

/// Integration seam: one shared gate covers admission AND a complete SQL tx.
/// No caller may nest this inside another gate. No estimates are inferred here.
#[cfg(test)]
#[derive(Debug)]
pub enum AdmissionFailure {
    Admission(super::write_admission_serial::Error),
    Sql(Failure),
}
#[cfg(test)]
pub fn admitted_batch<'c,T>(
    coordinator:&super::write_admission_serial::Coordinator,
    demands:&[super::write_admission_serial::Demand],
    sample:impl FnMut(&super::write_admission_serial::Volume)->Result<super::write_admission_serial::Sample,String>,
    db:&'c mut Connection,
    body:impl FnOnce(&Transaction<'c>)->rusqlite::Result<T>,
)->Result<T,AdmissionFailure>{
    use super::write_admission_serial::GuardFailure;
    coordinator.classified(demands,sample,||{
        let mut value=None;
        batch(db,|tx|{value=Some(body(tx)?);Ok(())})
            .map(|_|value.expect("successful transaction ran body"))
            .map_err(|e|{let unknown=e.must_close();(e,unknown)})
    }).map_err(|e|match e{GuardFailure::Admission(e)=>AdmissionFailure::Admission(e),GuardFailure::Write{error,..}=>AdmissionFailure::Sql(error)})
}

#[cfg(test)]
mod gate_sql_tests {
    use super::*;
    use crate::write_admission_serial::{Coordinator,Demand,Volume,Sample,GuardFailure,Error};
    fn d()->[Demand;1]{[Demand{volume:Volume("owned-test-volume".into()),additional_peak:100,floor:10}]}
    fn sample(_: &Volume)->Result<Sample,String>{Ok(Sample{available:110,existing_db:0,existing_wal:0,existing_temp:0})}
    fn io()->rusqlite::Error{rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(10),None)}
    fn files()->(std::path::PathBuf,Connection,Connection){
        let p=std::env::temp_dir().join(format!("fm-gate-owned-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&p).unwrap();
        let a=Connection::open(p.join("a.sqlite")).unwrap();let b=Connection::open(p.join("b.sqlite")).unwrap();
        for c in [&a,&b]{c.execute_batch("CREATE TABLE t(x INTEGER UNIQUE);INSERT INTO t VALUES(1);").unwrap();}
        (p,a,b)
    }
    #[test]
    fn two_disk_caches_confirmed_rollback_then_second_commit(){
        let (p,mut a,mut b)=files();let gate=Coordinator::isolated_test();
        let result=admitted_batch(&gate,&d(),sample,&mut a,|tx|{tx.execute("INSERT INTO t VALUES(1)",[])?;Ok(())});
        assert!(matches!(result,Err(AdmissionFailure::Sql(Failure{end:End::RolledBack,..}))));
        admitted_batch(&gate,&d(),sample,&mut b,|tx|{tx.execute("INSERT INTO t VALUES(2)",[])?;Ok(())}).unwrap();
        assert_eq!(a.query_row("SELECT count(*) FROM t",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(b.query_row("SELECT count(*) FROM t",[],|r|r.get::<_,i64>(0)).unwrap(),2);
        drop(a);drop(b);std::fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn two_disk_caches_unknown_commit_blocks_second_sql_and_retains_first(){
        let (p,mut a,mut b)=files();let gate=Coordinator::isolated_test();
        let result=gate.classified(&d(),sample,||batch_with_commit(&mut a,|tx|{tx.execute("INSERT INTO t VALUES(2)",[])?;Ok(())},|tx|{tx.commit()?;Err(io())}).map_err(|e|{let u=e.must_close();(e,u)}));
        assert!(matches!(result,Err(GuardFailure::Write{unknown:true,..})));
        let mut called=false;
        let second=admitted_batch(&gate,&d(),sample,&mut b,|tx|{called=true;tx.execute("INSERT INTO t VALUES(2)",[])?;Ok(())});
        assert!(matches!(second,Err(AdmissionFailure::Admission(Error::Quarantined))));assert!(!called);
        drop(a);drop(b);
        let a=Connection::open(p.join("a.sqlite")).unwrap();let b=Connection::open(p.join("b.sqlite")).unwrap();
        assert_eq!(a.query_row("SELECT count(*) FROM t",[],|r|r.get::<_,i64>(0)).unwrap(),2);
        assert_eq!(b.query_row("SELECT count(*) FROM t",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        drop(a);drop(b);std::fs::remove_dir_all(p).unwrap();
    }
}
