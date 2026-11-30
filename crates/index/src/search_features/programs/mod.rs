//! A temporary catalog beside the persisted file index. Original Entry/LocatedFile
//! values feed the existing actor capture, verification and successful-open receipt.
use fm_platform_windows::program_catalog::{Candidate,Report};
use crate::guarded_sql::{Connection};
use rusqlite::{params};
use std::collections::BTreeMap;
mod worker;
mod diagnostics;
pub(crate) use worker::Worker;

pub(crate) fn install(db:&Connection)->Result<(),String> {
    db.execute_batch(include_str!("schema.sql")).map_err(|e|e.to_string())
}
pub(crate) const SELECTION_SQL:&str="SELECT EXISTS(SELECT 1 FROM selected s WHERE s.session=? AND NOT EXISTS(SELECT 1 FROM results r WHERE r.session=s.session AND r.id=s.id))";
/// Dedup may replace a group's representative while a partial view preserves
/// selection. Refuse the entire batch rather than acting on invisible old aliases.
pub(crate) fn validate_selection(db:&Connection,session:i64)->Result<(),String> {
    let stale:bool=db.query_row(SELECTION_SQL,[session],|r|r.get(0)).map_err(|e|e.to_string())?;
    if stale {Err("Search selection changed; select current results again".into())}else{Ok(())}
}
#[derive(Default)]
pub(crate) struct Ids { ids:BTreeMap<String,i64>, next:i64, bytes:usize }
impl Ids {
    fn id(&mut self,candidate:&Candidate)->Result<i64,String> {
        // Full identity/path keys, no hash collisions and no reuse after refresh.
        let key=serde_json::to_string(&candidate.entry.file).map_err(|e|e.to_string())?;
        if let Some(id)=self.ids.get(&key) { return Ok(*id); }
        if self.ids.len()>=65536 || self.bytes.saturating_add(key.len())>8*1024*1024 { return Err("Program identity budget reached; restart search backend".into()); }
        self.next=self.next.checked_sub(1).ok_or("Program row identity exhausted")?;
        self.bytes+=key.len();self.ids.insert(key,self.next); Ok(self.next)
    }
}
pub(crate) fn replace(db:&Connection,ids:&mut Ids,report:&Report)->Result<(),String> {
    if report.entries.len()>fm_platform_windows::program_catalog::MAX_ENTRIES { return Err("Program entry budget exceeded".into()); }
    let tx=db.unchecked_transaction().map_err(|e|e.to_string())?;
    crate::range_mutation::clear_programs(&tx).map_err(|e|e.to_string())?;
    let mut encoded_rows=Vec::with_capacity(report.entries.len());
    for candidate in &report.entries {
        let e=&candidate.entry;
        let path=&e.file.path;
        if candidate.aliases.len()>16 || candidate.aliases.iter().any(|s|s.len()>32768) { return Err("Program alias budget exceeded".into()); }
        let ext=path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        encoded_rows.push(crate::range_mutation::owned_values(params![
            ids.id(candidate)?,crate::raw(path),crate::scope_key(path.parent().unwrap_or(std::path::Path::new(""))),
            serde_json::to_string(e).map_err(|e|e.to_string())?,e.name.to_lowercase(),crate::key(path),crate::scope_key(path),ext,
            e.size.min(i64::MAX as u64) as i64,e.modified_ms.min(i64::MAX as u64) as i64,
            format!("{}:{}",e.file.id.volume,e.file.id.object),path.to_string_lossy(),candidate.launch_key()?,
            candidate.preference(),serde_json::to_string(&candidate.aliases).map_err(|e|e.to_string())?,candidate.source.registered(),candidate.hidden_parent,
        ]).map_err(|e|e.to_string())?);
    }
    crate::range_mutation::insert_program_rows(&tx,"INSERT INTO program_entry VALUES(?1,?2,?3,X'',0,?4,?5,?6,?7,?8,0,?9,?10,?11,0,?12,?13,?14,?15,?16,?17)",encoded_rows).map_err(|e|e.to_string())?;
    tx.commit().map_err(|e|e.to_string())
}
/// Capture only already-indexed launch entries; no new directory registration or
/// filesystem enumeration. Bound SQLite work when no suffix index exists.
fn indexed(db:&Connection)->(Vec<std::path::PathBuf>,bool) {
    let deadline=std::time::Instant::now()+std::time::Duration::from_millis(25);
    if db.progress_handler(1000,Some(move ||std::time::Instant::now()>deadline)).is_err() {return(vec![],true);}
    let result=(||->Result<_,rusqlite::Error> {
        let mut stmt=db.prepare("SELECT e.json FROM entry e WHERE e.dir=0 AND e.ext IN('lnk','exe','com') AND e.refresh>=0 AND EXISTS(SELECT 1 FROM roots r WHERE r.path=e.root AND r.epoch=e.epoch) ORDER BY e.id LIMIT 4097")?;
        let rows=stmt.query_map([],|r|r.get::<_,String>(0))?;
        let mut paths=Vec::new();
        let mut bytes=0usize;
        for row in rows {let json=row?;
            bytes=bytes.saturating_add(json.len());
            if bytes>4*1024*1024 {return Err(rusqlite::Error::UserFunctionError("Indexed program byte budget exceeded".into()));}
            let entry:fm_contracts::Entry=serde_json::from_str(&json).map_err(|e|rusqlite::Error::UserFunctionError(Box::new(e)))?;paths.push(entry.file.path);}
        Ok(paths)
    })();
    let reset=db.progress_handler(0,None::<fn()->bool>);
    match (result,reset) {
        (Ok(mut paths),Ok(()))=>{let partial=paths.len()>4096;paths.truncate(4096);(paths,partial)},
        _=>(vec![],true),
    }
}
/// Alias fallback is deliberately restricted to simple ASCII literals. The normal
/// query compiler remains authoritative for Unicode, regex and boolean queries.
pub(crate) fn alias_matches(aliases:&str,text:&str,case:bool)->bool {
    if !text.is_ascii() { return false; }
    let Ok(aliases)=serde_json::from_str::<Vec<String>>(aliases) else { return false; };
    aliases.iter().any(|name| if case {name.contains(text)} else {name.to_ascii_lowercase().contains(text)})
}
#[cfg(test)]
mod tests;
