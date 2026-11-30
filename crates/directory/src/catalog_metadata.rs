//! Actor-only metadata publication. Native calls remain in the bounded I/O pool.
use super::*;
impl Catalog {
    /// One resolver completion already publishes a bounded set of row patches.
    /// Keep those cache updates in one transaction and publish only after commit.
    pub(crate) fn metadata_transaction(&self) -> Result<rusqlite::Transaction<'_>> {
        self.db.unchecked_transaction().map_err(err)
    }
    /// Only an explicit refresh resets terminal supplemental-metadata failures.
    /// Passive watcher scans retain the result until a new file version is observed.
    pub fn retry_failed_metadata(&self, root: RowId) -> Result<()> {
        self.db.execute("WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id) UPDATE node SET details=json_set(details,'$.verification','DirectorySnapshot') WHERE id IN(SELECT id FROM scope) AND available=1 AND json_type(details,'$.verification.Failed') IS NOT NULL",[root.0]).map(|_|()).map_err(err)
    }

    /// Only access observations actually ignored by a passive same-version scan
    /// need verification when entering access ordering. Fresh cache sorts do no IO.
    /// Terminal failures remain terminal until explicit Refresh.
    /// True means all current pending metadata consists of these stale access
    /// observations, so ordering can use the bounded resolver without a rescan.
    pub(crate) fn require_access_metadata(&self, root: RowId) -> Result<bool> {
        self.db.execute("WITH RECURSIVE scope(id) AS(SELECT id FROM node WHERE parent=?1 UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id) UPDATE node SET details=json_set(details,'$.verification','DirectorySnapshot') WHERE id IN(SELECT id FROM scope) AND available=1 AND id IN(SELECT node FROM stale_access) AND json_extract(details,'$.verification')='HandleVerified'",[root.0]).map_err(err)?;
        self.db.query_row("WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id) SELECT EXISTS(SELECT 1 FROM node WHERE id IN(SELECT id FROM scope) AND id IN(SELECT node FROM stale_access) AND available=1 AND json_extract(details,'$.verification')='DirectorySnapshot') AND NOT EXISTS(SELECT 1 FROM node WHERE id IN(SELECT id FROM scope) AND id NOT IN(SELECT node FROM stale_access) AND json_extract(details,'$.verification')='DirectorySnapshot')",[root.0],|r|r.get(0)).map_err(err)
    }
    pub(crate) fn access_order_batch(&self, root: RowId) -> Result<Vec<(RowId,Entry)>> {
        let mut s=self.db.prepare("WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id) SELECT n.path,n.name,n.volume,n.object,n.dir,n.link,n.size,n.modified,n.details,n.id FROM node n JOIN stale_access a ON a.node=n.id WHERE n.id IN(SELECT id FROM scope) AND n.available=1 AND json_extract(n.details,'$.verification')='DirectorySnapshot' ORDER BY n.id LIMIT ?2").map_err(err)?;
        let rows=s.query_map(params![root.0,DIRECTORY_PAGE as i64],|r|Ok((RowId(r.get("id")?),entry_row(r)?))).map_err(err)?.collect::<std::result::Result<Vec<_>,_>>().map_err(err)?;
        Ok(rows)
    }
    pub fn metadata_status(&self, panel: u64) -> Result<MetadataStatus> {
        self.db.query_row("SELECT (SELECT count(*) FROM node n INDEXED BY node_metadata_pending CROSS JOIN visible v WHERE json_extract(n.details,'$.verification')='DirectorySnapshot' AND json_extract(n.details,'$.attributes') IS NULL AND v.panel=?1 AND v.node=n.id),(SELECT count(*) FROM node n INDEXED BY node_metadata_failed CROSS JOIN visible v WHERE json_type(n.details,'$.verification.Failed') IS NOT NULL AND v.panel=?1 AND v.node=n.id)",[panel as i64],|r|Ok(MetadataStatus{pending:r.get(0)?,failed:r.get(1)?})).map_err(err)
    }
    pub fn pending_metadata(&self, root: RowId) -> Result<bool> {
        self.db.query_row("WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id) SELECT EXISTS(SELECT 1 FROM node WHERE id IN(SELECT id FROM scope) AND json_extract(details,'$.verification')='DirectorySnapshot')",[root.0],|r|r.get(0)).map_err(err)
    }
    pub fn capture_entries(&self, panel: u64, one: Option<RowId>) -> Result<Vec<(RowId, Entry)>> {
        let captured = self.capture(panel, one)?; // preserves limits and unavailable-row rejection
        let mut s=self.db.prepare("SELECT n.path,n.name,n.volume,n.object,n.dir,n.link,n.size,n.modified,n.details,n.id FROM node n WHERE (?2 IS NULL AND id IN(SELECT node FROM selection WHERE panel=?1)) OR (id=?2 AND id IN(SELECT node FROM visible WHERE panel=?1)) ORDER BY n.id").map_err(err)?;
        let rows = s
            .query_map(params![panel as i64, one.map(|id| id.0)], |r| {
                Ok((RowId(r.get("id")?), entry_row(r)?))
            })
            .map_err(err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(err)?;
        if rows.len() != captured.len() || rows.iter().zip(captured).any(|((_, e), f)| e.file != f)
        {
            return Err("captured rows changed before resolution".into());
        }
        Ok(rows)
    }
    pub fn apply_metadata(
        &self,
        row: RowId,
        expected: &Entry,
        result: std::result::Result<Entry, String>,
    ) -> Result<Option<(RowMetadata, bool)>> {
        self.ensure_not_retiring(row)?;
        let Ok(current) = self.entry(row) else {
            return Ok(None);
        };
        if current.file != expected.file {
            return Ok(None);
        };
        // A later scan/other completed request wins. Never overwrite newer catalog data.
        let was_available: bool = self.db.query_row("SELECT available FROM node WHERE id=?",[row.0],|r|r.get(0)).map_err(err)?;
        let identity_mismatch = result.as_ref().is_ok_and(|exact| exact.file != expected.file);
        let mut entry = current.clone();
        let mut changed_sort = false;
        if current == *expected || (current.details.verification.pending() && current.same_file_version(expected)) {
            entry = match result {
                Ok(exact)
                    if exact.file == expected.file && exact.details.verification.verified() =>
                {
                    exact
                }
                Ok(_) => {
                    entry.details.verification =
                        EntryVerification::Failed("文件身份校验不匹配，请刷新".into());
                    entry
                }
                Err(reason) => {
                    entry.details.verification =
                        EntryVerification::Failed(reason);
                    entry
                }
            };
            changed_sort = entry.size != current.size
                || entry.modified_ms != current.modified_ms
                || entry.details.created_ms != current.details.created_ms
                || entry.details.accessed_ms != current.details.accessed_ms
                || entry.details.attributes != current.details.attributes
                || entry.is_dir != current.is_dir
                || entry.details.verification.verified() != current.details.verification.verified();
            // A denied supplemental property read does not erase a directory record.
            // Operation capture still performs its own verified native read and fails closed.
            let available = was_available && !identity_mismatch;
            self.db.execute("UPDATE node SET dir=?,link=?,size=?,modified=?,details=?,available=? WHERE id=?",params![entry.is_dir,entry.is_link,entry.size.min(i64::MAX as u64) as i64,entry.modified_ms as i64,serde_json::to_string(&entry.details).map_err(err)?,available,row.0]).map_err(err)?;
            self.db.execute("DELETE FROM stale_access WHERE node=?",[row.0]).map_err(err)?;
            self.db.execute("DELETE FROM navigation_cached_fields WHERE node=?",[row.0]).map_err(err)?;
        }
        let available: bool = self
            .db
            .query_row("SELECT available FROM node WHERE id=?", [row.0], |r| {
                r.get(0)
            })
            .map_err(err)?;
        let state = match &entry.details.verification {
            EntryVerification::Failed(reason) if !available => LoadState::Failed(reason.clone()),
            _ => self.state(row)?,
        };
        Ok(Some((
            RowMetadata {
                row,
                expected: expected.file.clone(),
                entry,
                available,
                state,
            },
            changed_sort,
        )))
    }
}

#[cfg(test)]
#[path = "admission_metadata_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "metadata_batch_tests.rs"]
mod batch_tests;

#[cfg(test)]
#[path="read100_catalog_tests.rs"]
mod read100_tests;
