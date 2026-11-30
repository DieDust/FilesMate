//! Last catalog diagnostics live in the actor's TEMP database only.
use crate::guarded_sql::{Connection};
use rusqlite::{params};
pub(super) fn retain(db:&Connection,generation:u64,rows:&[(String,String)])->Result<(),String>{
 if rows.len()>33||rows.iter().any(|(_,s)|s.len()>65536){return Err("Program diagnostic budget exceeded".into())}
 let tx=db.unchecked_transaction().map_err(|e|e.to_string())?;
 tx.execute("DELETE FROM program_diagnostic",[]).map_err(|e|e.to_string())?;
 for (index,(severity,detail))in rows.iter().enumerate(){tx.execute("INSERT INTO program_diagnostic VALUES(?1,?2,?3,?4)",params![index as i64,generation.to_string(),severity,detail]).map_err(|e|e.to_string())?;}
 tx.commit().map_err(|e|e.to_string())
}
#[cfg(test)]mod tests{
 use super::*;
 fn db()->Connection{let db=Connection::open_in_memory().unwrap();db.execute_batch("CREATE TEMP TABLE program_diagnostic(ordinal INTEGER PRIMARY KEY,generation TEXT,severity TEXT,detail TEXT);").unwrap();db}
 #[test]fn retains_notes_and_raw_errors_with_generation(){let db=db();let rows=vec![("note".into(),r#"{"kind":"default_missing","raw_os_error":2}"#.into()),("issue".into(),r#"{"kind":"access_denied","raw_os_error":5}"#.into())];retain(&db,9,&rows).unwrap();let saved:Vec<(String,String,String)>=db.prepare("SELECT generation,severity,detail FROM program_diagnostic ORDER BY ordinal").unwrap().query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap().collect::<Result<_,_>>().unwrap();assert_eq!(saved.len(),2);assert_eq!(saved[0].0,"9");assert_eq!(saved[1].2,rows[1].1);}
 #[test]fn refresh_replaces_only_temp_diagnostics(){let db=db();retain(&db,1,&[("issue".into(),"old".into())]).unwrap();retain(&db,2,&[("note".into(),"new".into())]).unwrap();assert_eq!(db.query_row("SELECT detail FROM program_diagnostic",[],|r|r.get::<_,String>(0)).unwrap(),"new");assert_eq!(db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name='program_diagnostic'",[],|r|r.get::<_,i64>(0)).unwrap(),0);}
 #[test]fn oversized_diagnostic_fails_without_erasing_previous(){let db=db();retain(&db,1,&[("note".into(),"old".into())]).unwrap();assert!(retain(&db,2,&[("issue".into(),"x".repeat(65537))]).is_err());assert_eq!(db.query_row("SELECT detail FROM program_diagnostic",[],|r|r.get::<_,String>(0)).unwrap(),"old");}
}
