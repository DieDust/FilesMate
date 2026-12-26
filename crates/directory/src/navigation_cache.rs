//! Actor-owned stale-while-refresh membership. Derived sorted views are never shared.
//! Retained strings/blobs plus conservative row charges are bounded; SQLite's
//! existing file/page/RSS limits remain separate and are not claimed as24MiB.
use super::*;
use super::navigation_cache_policy::NODE_CHARGE;

pub(super) const SCHEMA:&str="CREATE TABLE IF NOT EXISTS navigation_cached_fields(node INTEGER PRIMARY KEY REFERENCES node ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS navigation_refresh(node INTEGER PRIMARY KEY REFERENCES node ON DELETE CASCADE);";
// A finished flat listing has no descendants below its files. Avoid
// materializing a recursive set of every file and looking each one up again.
// The parent-index limit check must succeed before choosing this path. Keep
// issues and expandable trees on the fully bounded recursive calculation.
const FLAT_LISTING: &str = "SELECT NOT EXISTS(SELECT 1 FROM issue)
    AND NOT EXISTS(SELECT 1 FROM node WHERE parent=?1 AND dir=1)";
pub(super) const MEASURE_FLAT: &str = "SELECT count(*), coalesce(sum(
    ?2 + length(path) + 2*length(base) + octet_length(name) + octet_length(key)
       + octet_length(kind) + octet_length(details) + octet_length(state)), 0)
    FROM node WHERE parent=?1 OR id=?1";
pub(super) const MEASURE:&str="WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id LIMIT ?2)
SELECT (SELECT count(*) FROM scope),
coalesce((SELECT sum(?3+length(path)+2*length(base)+length(CAST(name AS BLOB))+length(CAST(key AS BLOB))+length(CAST(kind AS BLOB))+length(CAST(details AS BLOB))+length(CAST(state AS BLOB))) FROM node WHERE id IN(SELECT id FROM scope)),0)
+coalesce((SELECT sum(128+coalesce(length(CAST(i.name AS BLOB)),0)+length(CAST(i.message AS BLOB))) FROM issue i JOIN scope s ON s.id=i.parent),0)";
// Only directories own child membership. Traverse them using the partial
// node_directory_parent index, then walk their immediate children when a
// statement also touches files. Flat directories avoid recursive file work.
pub(super) const MARK_FIELDS:&str="WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id WHERE n.dir=1)
INSERT OR REPLACE INTO navigation_cached_fields SELECT id FROM node WHERE parent IN(SELECT id FROM scope) AND coalesce(json_extract(details,'$.verification'),'HandleVerified')='HandleVerified' AND json_type(details)='object'";
pub(super) const DEMOTE:&str="WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id WHERE n.dir=1)
UPDATE node SET details=json_set(details,'$.verification','DirectorySnapshot') WHERE parent IN(SELECT id FROM scope) AND coalesce(json_extract(details,'$.verification'),'HandleVerified')='HandleVerified' AND json_type(details)='object'";
pub(super) const MARK_DIRECTORIES:&str="WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id WHERE n.dir=1)
INSERT OR IGNORE INTO navigation_refresh SELECT id FROM node WHERE dir=1 AND id IN(SELECT id FROM scope)";
pub(super) const INVALIDATE_DIRECTORY_STATE:&str="WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id WHERE n.dir=1)
UPDATE node SET state=?2 WHERE dir=1 AND id IN(SELECT id FROM scope)";
impl Catalog {
    pub(super) fn evict_inactive(tx:&rusqlite::Transaction<'_>,root:i64)->Result<()> {
        tx.execute("DELETE FROM node WHERE id=?1 AND parent IS NULL AND NOT EXISTS(SELECT 1 FROM panel WHERE root=?1)",[root]).map(|_|()).map_err(err)
    }
    pub(super) fn retire_navigation_root(&self,root:RowId)->Result<()> {
        if self.db.query_row("SELECT EXISTS(SELECT 1 FROM panel WHERE root=?)",[root.0],|r|r.get::<_,bool>(0)).map_err(err)? {return Ok(());}
        let mut next=self.navigation_roots.borrow().clone();
        let state=self.state(root)?;
        // An interrupted refresh still owns the last fully observed display
        // membership. A first-ever incomplete scan has no such baseline.
        let baseline=self.navigation_refresh_pending(root)?;
        let eligible=matches!(state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_))
            || (baseline&&matches!(state,LoadState::Unknown|LoadState::Loading|LoadState::Cancelled));
        // Immediate children alone can rule out reuse. Check the parent
        // index before summing paths and metadata across a large subtree.
        let child_limit = self.foreground_retirement.borrow().enabled.then(|| {
            self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM node WHERE parent=?1 LIMIT 1 OFFSET ?2)",
                params![root.0, next.measure_nodes().saturating_sub(2) as i64],
                |row| row.get::<_, bool>(0),
            ).ok()
        }).flatten();
        let too_many_children = child_limit == Some(true);
        let measure_timer=fm_contracts::directory_timing::enabled().then(std::time::Instant::now);
        let flat = eligible && child_limit == Some(false)
            && self.db.query_row(FLAT_LISTING, [root.0], |r| r.get::<_, bool>(0)).unwrap_or(false);
        let measurement = if flat {
            self.db.query_row(MEASURE_FLAT, params![root.0, NODE_CHARGE as i64],
                |r| Ok((r.get::<_, usize>(0)?, r.get::<_, usize>(1)?))).map(Some).map_err(err)
        } else if eligible && !too_many_children {
            self.db.query_row(MEASURE,params![root.0,next.measure_nodes()as i64,NODE_CHARGE as i64],|r|Ok((r.get::<_,usize>(0)?,r.get::<_,usize>(1)?))).map(Some).map_err(err)
        }else{Ok(None)};
        if let Some(t)=measure_timer {fm_contracts::directory_timing::emit("retirement_measure",Path::new(""),serde_json::json!({"root":root.0,"eligible":eligible,"flat":flat,"ok":measurement.is_ok(),"measurement":measurement.as_ref().ok(),"limit":next.measure_nodes(),"duration_ms":t.elapsed().as_secs_f64()*1000.}));}
        let measured=measurement.as_ref().ok().copied().flatten();
        let oversized = too_many_children || measured.is_some_and(|(count, bytes)|
            count >= next.measure_nodes() || bytes > next.bytes_limit());
        let bytes=match measurement {
            Ok(Some((_,bytes))) if !oversized => bytes,
            Ok(_)=>0,
            Err(error)=>{
                // The panel has already been removed; a cache bookkeeping error
                // must not restore a ghost panel or hold navigation/exit hostage.
                let cleanup=self.db.execute("DELETE FROM node WHERE id=?1 AND parent IS NULL AND NOT EXISTS(SELECT 1 FROM panel WHERE root=?1)",[root.0]).map_err(err);
                return Err(match cleanup{Ok(_)=>error,Err(second)=>format!("{error}; cache cleanup: {second}")});
            }
        };
        let evicted=next.retain(root.0,bytes);
        if oversized && self.try_defer_oversized_retirement(root).unwrap_or(false) {
            *self.navigation_roots.borrow_mut() = next;
            return Ok(());
        }
        // Reserve the bounded retirement slot for the largest eviction.
        // Retained roots already include NODE_CHARGE per row in their charge.
        let deferred = {
            let current = self.navigation_roots.borrow();
            evicted.iter().copied().filter_map(|victim| {
                let (nodes, bytes) = if victim == root.0 {
                    measured?
                } else {
                    let bytes = current.charge(victim)?;
                    (bytes / NODE_CHARGE, bytes)
                };
                (nodes < next.measure_nodes()).then_some((RowId(victim), nodes, bytes))
            }).max_by_key(|(_, _, bytes)| *bytes)
        };
        if let Some((victim, nodes, bytes)) = deferred
            && self.try_defer_retirement(victim, nodes, bytes, &evicted).unwrap_or(false)
        {
            *self.navigation_roots.borrow_mut() = next;
            return Ok(());
        }
        let tx=self.db.unchecked_transaction().map_err(err)?;
        for id in evicted {Self::evict_inactive(&tx,id)?;}
        tx.commit().map_err(err)?;*self.navigation_roots.borrow_mut()=next;Ok(())
    }
    pub(super) fn revive_navigation_root(&self,root:RowId)->Result<bool> {
        let mut next=self.navigation_roots.borrow().clone();if !next.activate(root.0){return Ok(false);}
        let tx=self.db.unchecked_transaction().map_err(err)?;
        Self::prepare_navigation_refresh(&tx, root)?;
        tx.commit().map_err(err)?;*self.navigation_roots.borrow_mut()=next;Ok(true)
    }
    pub(super) fn prepare_navigation_refresh(tx:&rusqlite::Transaction<'_>, root:RowId)->Result<()> {
        // Fresh native root identity/path validation occurs before install_panel.
        // Children from the unwatched interval are display data, never proof.
        // REPLACE counts an existing marker too. No matched handle proof
        // means there is nothing to demote and no second metadata walk.
        if tx.execute(MARK_FIELDS,[root.0]).map_err(err)? != 0 {
            tx.execute(DEMOTE,[root.0]).map_err(err)?;
        }
        tx.execute(MARK_DIRECTORIES,[root.0]).map_err(err)?;
        tx.execute(INVALIDATE_DIRECTORY_STATE,params![root.0,state_text(&LoadState::Unknown)]).map_err(err)?;
        Ok(())
    }
    pub(crate) fn navigation_refresh_pending(&self,node:RowId)->Result<bool> {
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM navigation_refresh WHERE node=?)",[node.0],|r|r.get(0)).map_err(err)
    }
    pub(crate) fn discard_failed_navigation_refresh(&self,node:RowId)->Result<()> {
        if !self.navigation_refresh_pending(node)?{return Ok(());}
        let tx=self.db.unchecked_transaction().map_err(err)?;
        // A newly denied/failed enumeration must not leave old content presented
        // as the result of that failed read. Original error reporting is retained.
        tx.execute("DELETE FROM node WHERE parent=?",[node.0]).map_err(err)?;
        tx.execute("DELETE FROM navigation_cached_fields WHERE node=?",[node.0]).map_err(err)?;
        tx.execute("DELETE FROM navigation_refresh WHERE node=?",[node.0]).map_err(err)?;
        tx.commit().map_err(err)
    }
}
