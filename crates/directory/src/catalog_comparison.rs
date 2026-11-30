use super::{Catalog, Result, err};
use crate::comparison::Member;
use fm_contracts::{Cancel, DIRECTORY_CACHE_BYTES, RowId};
use rusqlite::params;

impl Catalog {
    pub(crate) fn comparison_members(
        &self,
        panel: u64,
        root: RowId,
        cancel: &Cancel,
    ) -> Result<Vec<Member>> {
        let mut query = self
            .db
            .prepare(
                "SELECT n.id,n.name,n.dir,n.link,n.size,n.modified FROM visible v
             JOIN node n ON n.id=v.node WHERE v.panel=?1 AND v.depth=0 AND n.parent=?2
             AND n.available ORDER BY v.seq",
            )
            .map_err(err)?;
        let mut rows = query.query(params![panel as i64, root.0]).map_err(err)?;
        let mut members = Vec::new();
        let mut bytes = 0_u64;
        while let Some(row) = rows.next().map_err(err)? {
            if cancel.is_cancelled() {
                return Err("comparison was cancelled".into());
            }
            let name: String = row.get(1).map_err(err)?;
            bytes += (name.len() + std::mem::size_of::<Member>()) as u64;
            if bytes > DIRECTORY_CACHE_BYTES / 8 {
                return Err("folder comparison exceeds the listing memory budget".into());
            }
            members.push(Member {
                row: RowId(row.get(0).map_err(err)?),
                name,
                directory: row.get(2).map_err(err)?,
                link: row.get(3).map_err(err)?,
                size: row.get::<_, i64>(4).map_err(err)? as u64,
                modified_ms: row.get::<_, i64>(5).map_err(err)? as u64,
            });
        }
        Ok(members)
    }

    pub(crate) fn select_comparison(
        &mut self,
        panel: u64,
        root: RowId,
        rows: Vec<RowId>,
    ) -> Result<Option<RowId>> {
        let tx = self.db.transaction().map_err(err)?;
        tx.execute("DELETE FROM selection WHERE panel=?", [panel as i64])
            .map_err(err)?;
        {
            let mut insert = tx.prepare(
                "INSERT OR IGNORE INTO selection(panel,node) SELECT v.panel,v.node FROM visible v
                 JOIN node n ON n.id=v.node WHERE v.panel=?1 AND v.node=?2 AND v.depth=0
                 AND n.parent=?3 AND n.available",
            ).map_err(err)?;
            for row in &rows {
                if insert
                    .execute(params![panel as i64, row.0, root.0])
                    .map_err(err)?
                    != 1
                {
                    return Err("comparison selection changed; refresh the comparison".into());
                }
            }
        }
        tx.commit().map_err(err)?;
        Ok(rows.first().copied())
    }
}
