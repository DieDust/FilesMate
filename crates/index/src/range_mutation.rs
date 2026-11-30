//! Bounded keyset mutations within the caller's existing transaction.
//! Never commit a prefix: epoch, dirty proof and root state publish atomically.
use crate::guarded_sql::{Connection,MeasuredWork,MeasuredDbState,PlannedMutation,WorkTarget};
use rusqlite::{types::Value,params_from_iter};
const MAX_ROWS:usize=128;
const TARGET_BYTES:u64=256*1024;
const ENTRY_BYTES:&str="coalesce(length(path),0)+coalesce(length(parent),0)+coalesce(length(root),0)+coalesce(length(scopepath),0)+coalesce(length(CAST(json AS BLOB)),0)+coalesce(length(CAST(namekey AS BLOB)),0)+coalesce(length(CAST(pathkey AS BLOB)),0)+coalesce(length(CAST(pathtext AS BLOB)),0)+coalesce(length(CAST(identity AS BLOB)),0)+coalesce(length(CAST(ext AS BLOB)),0)+64";
fn error(s:&str)->rusqlite::Error{rusqlite::Error::ToSqlConversionFailure(s.into())}
fn add(a:u64,b:u64)->rusqlite::Result<u64>{a.checked_add(b).ok_or_else(||error("measured range size overflow"))}
#[derive(Clone)]pub(super) enum Selection{
 Root(Vec<u8>), RootEpoch{root:Vec<u8>,epoch:i64}, RootRefresh{root:Vec<u8>,refresh:i64},
 OldEpoch{root:Vec<u8>,epoch:i64}, Refresh(i64), CleanEpoch{root:Vec<u8>,epoch:i64},
 PathRange{root:Vec<u8>,key:String,pattern:String},
}
impl Selection{fn predicate(&self)->(&'static str,Vec<Value>){match self{
 Self::Root(root)=>("root=?",vec![root.clone().into()]),
 Self::RootEpoch{root,epoch}=>("root=? AND epoch=?",vec![root.clone().into(),(*epoch).into()]),
 Self::RootRefresh{root,refresh}=>("root=? AND refresh=?",vec![root.clone().into(),(*refresh).into()]),
 Self::OldEpoch{root,epoch}=>("root=? AND epoch!=? AND refresh!=-1",vec![root.clone().into(),(*epoch).into()]),
 Self::Refresh(refresh)=>("refresh=?",vec![(*refresh).into()]),
 Self::CleanEpoch{root,epoch}=>("root=? AND epoch=? AND refresh=0",vec![root.clone().into(),(*epoch).into()]),
 Self::PathRange{root,key,pattern}=>("root=? AND (pathkey=? OR pathkey LIKE ? ESCAPE '\\')",vec![root.clone().into(),key.clone().into(),pattern.clone().into()]),
}}}
#[derive(Clone)]pub(super) enum Change{Delete,Refresh(i64),Epoch(i64),Root(Vec<u8>),StageRoot(Vec<u8>)}
impl Change{fn sql(&self)->(&'static str,Vec<Value>){match self{
 Self::Delete=>("DELETE FROM entry WHERE id=?",vec![]),
 Self::Refresh(value)=>("UPDATE entry SET refresh=? WHERE id=?",vec![(*value).into()]),
 Self::Epoch(value)=>("UPDATE entry SET epoch=? WHERE id=?",vec![(*value).into()]),
 Self::Root(value)=>("UPDATE entry SET root=? WHERE id=?",vec![value.clone().into()]),
 Self::StageRoot(value)=>("UPDATE entry SET path=CAST(X'00464D31342D454E54525900' || CAST(id AS TEXT) AS BLOB),root=?,refresh=-1 WHERE id=?",vec![value.clone().into()]),
}}}
fn value_bytes(v:&Value)->u64{match v{Value::Text(s)=>s.len() as u64,Value::Blob(b)=>b.len() as u64,_=>8}}
fn temp_state(db:&Connection,target:WorkTarget)->rusqlite::Result<Option<MeasuredDbState>>{if target==WorkTarget::MainEntries{return Ok(None)}Ok(Some(MeasuredDbState{
 page_count:db.query_row("PRAGMA temp.page_count",[],|r|r.get(0))?,
 page_size:db.query_row("PRAGMA temp.page_size",[],|r|r.get(0))?,
 freelist_count:db.query_row("PRAGMA temp.freelist_count",[],|r|r.get(0))?,
}))}
pub(super) fn apply(db:&Connection,selection:Selection,change:Change)->rusqlite::Result<usize>{
 if db.is_autocommit(){let tx=db.unchecked_transaction()?;let n=apply(&tx,selection,change)?;tx.commit()?;return Ok(n)}
 let (predicate,values)=selection.predicate();let(sql,set)=change.sql();
 mutate(db,WorkTarget::MainEntries,"entry",ENTRY_BYTES,predicate,values,sql,set,!matches!(change,Change::Delete))
}
/// Legacy key conversion shares the owner's migration transaction. Each exact
/// row update is measured; no unbounded UPDATE script exemption is granted.
pub(super) fn migrate_scope_keys(db:&Connection)->rusqlite::Result<usize>{
 if db.is_autocommit(){return Err(error("scope migration requires owned transaction"))}
 let n=mutate(db,WorkTarget::MainEntries,"entry",ENTRY_BYTES,"1",vec![],
  "UPDATE entry SET parent=fm_scope_pack(parent),scopepath=fm_scope_pack(scopepath) WHERE id=?",vec![],true)?;
 db.execute("UPDATE metadata SET value=5 WHERE key='schema' AND value=4",[])?;
 Ok(n)
}
pub(super) fn clear_programs(db:&Connection)->rusqlite::Result<usize>{
 if db.is_autocommit(){return Err(error("program replacement requires owned transaction"))}
 mutate(db,WorkTarget::TempPrograms,"program_entry",&format!("{ENTRY_BYTES}+coalesce(length(CAST(aliases AS BLOB)),0)+coalesce(length(CAST(launch_key AS BLOB)),0)+24"),"1",vec![],"DELETE FROM program_entry WHERE id=?",vec![],false)
}
fn mutate(db:&Connection,target:WorkTarget,table:&str,bytes:&str,predicate:&str,values:Vec<Value>,sql:&str,set:Vec<Value>,update:bool)->rusqlite::Result<usize>{
 let mut last=None::<i64>;let mut count=0usize;
 // Closed predicates only. Materialize under the same original transaction;
 // rejected preflight changes neither SQL state nor the transaction's status.
 let query=format!("SELECT id,{bytes} FROM {table} WHERE ({predicate}) AND (? IS NULL OR id>?) ORDER BY id LIMIT {MAX_ROWS}");
 loop{
  let mut select=values.clone();select.push(last.map(Value::Integer).unwrap_or(Value::Null));select.push(last.map(Value::Integer).unwrap_or(Value::Null));
  let rows={let mut stmt=db.prepare(&query)?;let rows=stmt.query_map(params_from_iter(select.iter()),|r|Ok((r.get::<_,i64>(0)?,r.get::<_,u64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;rows};
  if rows.is_empty(){break}
  let mut initial_bytes=0;let mut chosen=Vec::new();
  for row in rows{let next=add(initial_bytes,row.1)?;if !chosen.is_empty()&&next>TARGET_BYTES{break}initial_bytes=next;chosen.push(row);}
  let mut stmt=db.prepare(sql)?;
  let (_scope,args)=loop{
   let old_bytes=chosen.iter().try_fold(0,|n,(_,bytes)|add(n,*bytes))?;
   let mut args=Vec::new();let mut mutations=Vec::new();let mut added=0;
   for(id,_)in &chosen{let mut bind=set.clone();bind.push((*id).into());for v in &bind{added=add(added,value_bytes(v))?;}
    mutations.push(PlannedMutation{sql:sql.into(),expanded_sql:stmt.expanded_for(params_from_iter(bind.iter()))?});args.push(bind);
   }
   let new_bytes=if update{add(old_bytes,add(added,chosen.len() as u64*32)?)?}else{0};
   let work=MeasuredWork{target,rows:chosen.len() as u64,old_bytes,new_bytes,mutations,temp_state:temp_state(db,target)?};
   match db.try_scope_measured_work(work){
    Ok(scope)=>break(scope,args),
    Err(crate::guarded_sql::MeasuredPreflightError::InsufficientSpace{..}) if chosen.len()>1=>{chosen.truncate((chosen.len()/2).max(1));},
    Err(e)=>return Err(e.into_sqlite()),
   }
  };
  // Only accepted descriptors execute. A real step failure is never retried;
  // caller must roll back the entire original transaction, including prefixes.
  for bind in &args{let n=stmt.execute(params_from_iter(bind.iter()))?;if n!=1{return Err(error("measured row changed inside owned transaction"))}count=count.checked_add(n).ok_or_else(||error("range count overflow"))?;}
  last=Some(chosen.last().unwrap().0);
 }
 Ok(count)
}
/// Serialized TEMP program replacement is adaptive within the same transaction.
/// Retain rejected suffixes in pending; never discard rows when halving a prefix.
pub(super) fn insert_program_rows(db:&Connection,sql:&str,rows:Vec<Vec<Value>>)->rusqlite::Result<()>{
 if db.is_autocommit(){return Err(error("program replacement requires owned transaction"))}
 let mut pending=std::collections::VecDeque::from(rows);
 while !pending.is_empty(){let mut chunk=Vec::new();let mut bytes=0;
  for row in pending.iter().take(MAX_ROWS){let n=row.iter().try_fold(0,|a,v|add(a,value_bytes(v)))?;if !chunk.is_empty()&&add(bytes,n)?>TARGET_BYTES{break}bytes=add(bytes,n)?;chunk.push(row.clone());}
  let mut stmt=db.prepare(sql)?;
  let _scope=loop{
   let new_bytes=chunk.iter().try_fold(0,|sum,row|row.iter().try_fold(sum,|a,v|add(a,value_bytes(v))))?;
   let mutations=chunk.iter().map(|row|Ok(PlannedMutation{sql:sql.into(),expanded_sql:stmt.expanded_for(params_from_iter(row.iter()))?})).collect::<rusqlite::Result<Vec<_>>>()?;
   let work=MeasuredWork{target:WorkTarget::TempPrograms,rows:chunk.len() as u64,old_bytes:0,new_bytes,mutations,temp_state:temp_state(db,WorkTarget::TempPrograms)?};
   match db.try_scope_measured_work(work){
    Ok(scope)=>break scope,
    Err(crate::guarded_sql::MeasuredPreflightError::InsufficientSpace{..}) if chunk.len()>1=>{chunk.truncate((chunk.len()/2).max(1));},
    Err(e)=>return Err(e.into_sqlite()),
   }
  };
  for row in chunk{stmt.execute(params_from_iter(row.iter()))?;pending.pop_front();}
 }
 Ok(())
}

pub(super) fn owned_values(params:&[&dyn rusqlite::ToSql])->rusqlite::Result<Vec<Value>>{
 params.iter().map(|p|match p.to_sql()?{rusqlite::types::ToSqlOutput::Owned(v)=>Ok(v),rusqlite::types::ToSqlOutput::Borrowed(v)=>Value::try_from(v).map_err(|e|rusqlite::Error::ToSqlConversionFailure(Box::new(e))),_=>Err(error("unsupported measured parameter encoding"))}).collect()
}
