//! Automatic recovery never clears a terminal write/scan failure. Rebuild is explicit.
use super::*;
pub(super) fn automatic(r:&Root)->bool {
    !r.build_paused && !r.awaiting_receipt && !matches!(r.state,LoadState::Failed(_))
}
pub(super) fn fail(r:&mut Root,message:String) {
    r.scan_cancel.cancel();
    r.queued=false;
    r.cursor=None;r.journal=None;r.recovery=None;
    // Preserve the first useful failure over later cancellation/cleanup errors.
    if !matches!(r.state,LoadState::Failed(_)) {
        r.state=LoadState::Failed(message);
        r.issues=r.issues.saturating_add(1);
    }
}
pub(super) fn resync(db:&mut Connection,roots:&mut HashMap<PathBuf,Root>)->Result<(),String> {
    let jobs=roots.values().filter(|r|automatic(r)).map(|r|
        r.epoch.checked_add(1).map(|epoch|(r.file.path.clone(),epoch))
            .ok_or_else(||"索引代次已用尽".to_string()))
        .collect::<Result<Vec<_>,_>>()?;
    if jobs.is_empty() {return Ok(());}
    // Do not invalidate paused/failed roots or queue a new epoch before ALL
    // required metadata commits. Disk-full rolls back the whole resync request.
    let tx=db.transaction().map_err(error)?;
    for (path,epoch) in &jobs {
        range_mutation::apply(&tx,range_mutation::Selection::Root(raw(path)),range_mutation::Change::Refresh(-1)).map_err(error)?;
        let changed=tx.execute("UPDATE roots SET epoch=?,state='resync' WHERE path=?",params![epoch,raw(path)]).map_err(error)?;
        if changed!=1 {return Err("索引登记根在重同步前已变化".into());}
    }
    tx.commit().map_err(error)?;
    for (path,epoch) in jobs {
        let r=roots.get_mut(&path).expect("resync retains actor-owned roots");
        r.scan_cancel.cancel();r.scan_cancel=Cancel::default();
        r.recovery=None;r.cursor=None;r.journal=None;
        r.epoch=epoch;r.state=LoadState::Loading;r.queued=true;
    }
    Ok(())
}
#[cfg(test)]
#[path="scan_lifecycle_tests.rs"]
mod tests;
