//! Direct import only for a proven empty parent and a pristine immutable stage.
//! The original root binding, transaction, cancellation and stage loan remain.
use super::*;
#[cfg(test)]std::thread_local!{static REFERENCE:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
#[cfg(test)]pub(super)struct Reference(bool);
#[cfg(test)]impl Drop for Reference{fn drop(&mut self){REFERENCE.with(|v|v.set(self.0));}}
#[cfg(test)]pub(super)fn reference()->Reference{Reference(REFERENCE.with(|v|v.replace(true)))}
#[cfg(test)]std::thread_local!{static HITS:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}
#[cfg(test)]pub(super)fn hits()->usize{HITS.with(std::cell::Cell::get)}
fn enabled()->bool{#[cfg(test)]{return !REFERENCE.with(std::cell::Cell::get);}#[cfg(not(test))]{true}}
pub(super)fn eligible(tx:&rusqlite::Transaction<'_>,before:i64,first_enabled:bool,unknown_count:usize,unknown_empty:bool,inline:bool)->Result<bool>{
 // Diagnostics observe the selected algorithm, rather than forcing the slower
 // staging import and reporting its timings as normal application behavior.
 if !enabled()||!first_enabled||before!=0||unknown_count!=0||!unknown_empty{return Ok(false);}
 // A native inline payload only publishes after a complete enumeration, and
 // does not carry a separate bad-entry table.
 if inline{return Ok(true);}
 tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM incoming.bad)",[],|r|r.get(0)).map_err(err)
}
pub(super)fn publish(tx:rusqlite::Transaction<'_>,id:RowId,stage:&ScanStage,root_link:bool,cancel:&Cancel,work:Option<(u64,i64)>,frontier:&mut FrontierPublication,steps:&mut diagnostics::ScanApplyTiming)->Result<ScanPublication>{
 #[cfg(test)]HITS.with(|h|h.set(h.get()+1));
 steps.mark(2);steps.mark(3);steps.mark(4);
 // A complete bounded snapshot for an empty parent can go straight into the
 // catalog. The catalog enforces unique names inside the owning transaction.
 #[cfg(windows)]
 let packed = stage.packed.as_ref().map(|payload| &payload.rows);
 #[cfg(not(windows))]
 let packed = None::<()>;
 let import = || -> Result<usize> {
     #[cfg(windows)]
     if let Some(rows) = packed {
         return super::folder_size_candidates::bulk_insert(&tx, id,
             || rows.select_into(&tx, &stage.entry.file, cancel, Some(id)));
     }
     match &stage.inline {
         Some(payload) => payload.insert_children(&tx, id),
         None => tx.execute(
             "INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state)
              SELECT ?,path,base,name,key,kind,volume,object,dir,link,size,modified,details,? FROM incoming.stage",
             params![id.0, state_text(&LoadState::Unknown)],
         ).map_err(err),
     }
 };
 let count = match import() {
     Ok(count) => count,
     Err(_) if cancel.is_cancelled() => {
         tx.rollback().map_err(err)?;
         return Ok(ScanPublication::Cancelled);
     }
     Err(error) => return Err(error),
 };
 if fm_contracts::directory_timing::enabled() {
     let carrier = if packed.is_some() { "native_stream" }
         else if stage.inline.is_some() { "bounded_memory" } else { "file" };
     fm_contracts::directory_timing::emit("catalog_pristine_import", &stage.entry.file.path,
         serde_json::json!({"entries":count, "carrier":carrier}));
 }
 if count>0 {steps.mark(8);}
 finish_complete(tx,id,stage,root_link,cancel,work,frontier,steps,count,count>0)
}

pub(super) fn finish_complete(
    tx: rusqlite::Transaction<'_>, id: RowId, _stage: &ScanStage, root_link: bool, cancel: &Cancel,
    work: Option<(u64, i64)>, frontier: &mut FrontierPublication, steps: &mut diagnostics::ScanApplyTiming,
    count: usize, membership_changed: bool,
) -> Result<ScanPublication> {
 steps.membership_noop(!membership_changed);
 steps.mark(9);
 tx.execute("DELETE FROM issue WHERE parent=?",[id.0]).map_err(err)?;steps.mark(10);
 let state=if count==0{LoadState::Empty}else{LoadState::Complete};
 let previous=tx.query_row("SELECT state FROM node WHERE id=?",[id.0],|r|r.get(0)).map(state_read).map_err(err)?;
 tx.execute("UPDATE node SET state=? WHERE id=?",params![state_text(&state),id.0]).map_err(err)?;
 let changed=membership_changed||previous!=state;steps.mark(11);
 if let Some((panel,depth))=work{expansion_work::finish_work_in(&tx,panel,id,depth,!root_link)?;}
 #[cfg(test)]crate::commit_test_gate::hit(&_stage.entry.file.path,&_stage.file,crate::commit_test_gate::Point::BeforeCommit,!tx.is_autocommit());
 if cancel.is_cancelled(){tx.rollback().map_err(err)?;return Ok(ScanPublication::Cancelled);}
 steps.mark(12);
 tx.execute("DELETE FROM navigation_cached_fields WHERE node IN(SELECT id FROM node WHERE parent=?)",[id.0]).map_err(err)?;
 tx.execute("DELETE FROM navigation_refresh WHERE node=?",[id.0]).map_err(err)?;
 // Keep the original scratch-table postcondition even on a reused Catalog.
 tx.execute_batch("DELETE FROM stage; DELETE FROM bad;").map_err(err)?;steps.mark(13);
 tx.commit().map_err(err)?;if work.is_some(){*frontier=FrontierPublication::Committed;}steps.mark(14);
 Ok(ScanPublication::Applied(changed))
}
