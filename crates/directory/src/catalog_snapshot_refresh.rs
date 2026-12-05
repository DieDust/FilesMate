//! Reconcile small content changes directly from a complete native snapshot.
use super::{ROW_CHANGED, Result, err};
use fm_contracts::RowId;
use rusqlite::{Transaction, params};

const MAX_CHANGES: usize = 128;

struct Change {
    id: i64,
    size: i64,
    modified: i64,
    details: String,
}

/// The stage and the current tree have the same unique member names and IDs.
/// Changes that may need metadata retention or rename handling use the
/// ordinary reconciliation path. No writes occur until the proof is complete.
pub(super) fn apply(tx: &Transaction<'_>, parent: RowId, before: i64) -> Result<Option<usize>> {
    let same_count: bool = tx.query_row(
        "SELECT ?1=(SELECT count(*) FROM incoming.stage)
                AND NOT EXISTS(SELECT 1 FROM incoming.bad)",
        [before], |row| row.get(0),
    ).map_err(err)?;
    if !same_count { return Ok(None); }

    let mut changes = Vec::new();
    {
        let native = "json_extract(s.details,'$.verification') IS 'DirectorySnapshot'";
        let mut statement = tx.prepare(&format!(
            "SELECT coalesce(n.id,0),s.size,s.modified,s.details,
                    n.id IS NOT NULL AND n.available=1
                    AND n.volume=s.volume AND n.object=s.object AND n.dir=s.dir AND n.link=s.link
                    AND n.path IS s.path AND n.name IS s.name AND n.key IS s.key AND n.kind IS s.kind
                    AND (n.modified IS NOT s.modified OR (n.dir=0 AND n.size IS NOT s.size))
                    AND ({native})
             FROM incoming.stage s LEFT JOIN node n ON n.parent=?1 AND n.base=s.base
             WHERE n.id IS NULL OR {ROW_CHANGED} OR NOT ({native})
             LIMIT ?2",
        )).map_err(err)?;
        let mut rows = statement.query(params![parent.0, MAX_CHANGES + 1]).map_err(err)?;
        while let Some(row) = rows.next().map_err(err)? {
            if changes.len() == MAX_CHANGES || !row.get::<_, bool>(4).map_err(err)? {
                return Ok(None);
            }
            changes.push(Change {
                id: row.get(0).map_err(err)?,
                size: row.get(1).map_err(err)?,
                modified: row.get(2).map_err(err)?,
                details: row.get(3).map_err(err)?,
            });
        }
    }
    if !changes.is_empty() {
        let mut update = tx.prepare("UPDATE node SET size=?,modified=?,details=? WHERE id=?").map_err(err)?;
        let mut clear = tx.prepare("DELETE FROM stale_access WHERE node=?").map_err(err)?;
        for change in &changes {
            clear.execute([change.id]).map_err(err)?;
            update.execute(params![change.size, change.modified, change.details, change.id]).map_err(err)?;
        }
    }
    Ok(Some(changes.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn content_change_applies_but_metadata_or_identity_change_requires_reconciliation() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("ATTACH DATABASE ':memory:' AS incoming;
            CREATE TABLE node(id, parent, base, path, name, key, kind, volume, object,
                              dir, link, size, modified, details, available);
            CREATE TABLE stale_access(node INTEGER PRIMARY KEY);
            CREATE TABLE incoming.stage(base, path, name, key, kind, volume, object,
                                        dir, link, size, modified, details);
            CREATE TABLE incoming.bad(base);
            INSERT INTO node VALUES(2,1,'a','root/a','a','a','txt',7,22,0,0,1,1,
                '{\"verification\":\"DirectorySnapshot\",\"accessed_ms\":2}',1);
            INSERT INTO stale_access VALUES (2);
            INSERT INTO incoming.stage SELECT base,path,name,key,kind,volume,object,
                dir,link,2,modified,details FROM node;").unwrap();
        let tx = db.transaction().unwrap();
        assert_eq!(apply(&tx, RowId(1), 1).unwrap(), Some(1));
        assert_eq!(tx.query_row("SELECT size FROM node", [], |row| row.get::<_, u64>(0)).unwrap(), 2);
        assert_eq!(tx.query_row("SELECT count(*) FROM stale_access", [], |row| row.get::<_, u64>(0)).unwrap(), 0);
        assert_eq!(apply(&tx, RowId(1), 1).unwrap(), Some(0));
        tx.execute("UPDATE incoming.stage SET details=json_set(details,'$.accessed_ms',3)", []).unwrap();
        assert_eq!(apply(&tx, RowId(1), 1).unwrap(), None);
        tx.execute("UPDATE incoming.stage SET size=3,object=23", []).unwrap();
        assert_eq!(apply(&tx, RowId(1), 1).unwrap(), None);
        assert_eq!(tx.query_row("SELECT size FROM node", [], |row| row.get::<_, u64>(0)).unwrap(), 2);
    }
}
