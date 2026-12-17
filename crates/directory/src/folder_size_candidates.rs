//! Candidate discovery reads only already accepted catalog children, never the filesystem.
use super::*;
pub(super) const EPOCH_SCHEMA: &str = r#"
CREATE TEMP TABLE folder_size_policy_change(node INTEGER PRIMARY KEY);
CREATE TEMP TRIGGER size_policy_update AFTER UPDATE ON main.node
WHEN old.parent IS NOT new.parent OR old.path IS NOT new.path OR old.volume IS NOT new.volume
 OR old.object IS NOT new.object OR old.dir IS NOT new.dir OR old.link IS NOT new.link OR old.available IS NOT new.available
BEGIN INSERT OR REPLACE INTO folder_size_policy_change VALUES(new.id); DELETE FROM folder_size_policy_change WHERE node=new.id; END;
CREATE TEMP TABLE folder_size_epoch(root INTEGER PRIMARY KEY,value INTEGER NOT NULL);
CREATE TEMP TABLE folder_size_retired(root INTEGER PRIMARY KEY);
CREATE TEMP TRIGGER size_delete AFTER DELETE ON main.node BEGIN
 -- Mirror size_insert for the common flat-directory case. Walking ancestors
 -- separately for every direct child magnifies the cost of closing a large tab.
 UPDATE folder_size_epoch SET value=min(value+1,9223372036854775807)
 WHERE root=CASE
  WHEN old.parent IS NULL THEN NULL
  WHEN (SELECT parent IS NULL FROM node WHERE id=old.parent) THEN old.parent
  ELSE (
   WITH RECURSIVE lineage(id) AS(
    VALUES(old.parent) UNION SELECT n.parent FROM node n JOIN lineage l ON n.id=l.id WHERE n.parent IS NOT NULL
   )
   SELECT id FROM node WHERE parent IS NULL AND id IN(SELECT id FROM lineage)
  )
 END;
 DELETE FROM folder_size_epoch WHERE root=old.id;
 INSERT OR REPLACE INTO folder_size_retired SELECT old.id WHERE old.parent IS NULL;
 DELETE FROM folder_size_retired WHERE root=old.id;
END;
CREATE TEMP TRIGGER size_update AFTER UPDATE ON main.node
WHEN old.parent IS NOT new.parent OR old.path IS NOT new.path
 OR old.volume IS NOT new.volume OR old.object IS NOT new.object
 OR old.dir IS NOT new.dir OR old.link IS NOT new.link
 OR (new.dir=0 AND old.size IS NOT new.size) OR old.modified IS NOT new.modified
 OR old.available IS NOT new.available
 OR (new.state='"Unknown"' AND old.state IS NOT new.state)
 OR (json_extract(old.details,'$.created_ms') IS NOT NULL AND json_extract(new.details,'$.created_ms') IS NOT NULL
     AND json_extract(old.details,'$.created_ms') IS NOT json_extract(new.details,'$.created_ms'))
 OR (json_extract(old.details,'$.attributes') IS NOT NULL AND json_extract(new.details,'$.attributes') IS NOT NULL
     AND json_extract(old.details,'$.attributes') IS NOT json_extract(new.details,'$.attributes'))
BEGIN UPDATE folder_size_epoch SET value=min(value+1,9223372036854775807) WHERE root IN(WITH RECURSIVE lineage(id) AS(VALUES(old.parent),(new.id) UNION SELECT n.parent FROM node n JOIN lineage l ON n.id=l.id WHERE n.parent IS NOT NULL) SELECT id FROM node WHERE parent IS NULL AND id IN(SELECT id FROM lineage)); END;
"#;

pub(super) const SIZE_INSERT_TRIGGER: &str = r#"
CREATE TEMP TRIGGER size_insert AFTER INSERT ON main.node BEGIN
 INSERT OR IGNORE INTO folder_size_epoch SELECT new.id,0 WHERE new.parent IS NULL;
 -- The ancestry lookup is needed only below the root's direct children.
 UPDATE folder_size_epoch SET value=min(value+1,9223372036854775807)
 WHERE root=CASE
  WHEN new.parent IS NULL THEN new.id
  WHEN (SELECT parent IS NULL FROM node WHERE id=new.parent) THEN new.parent
  ELSE (
   WITH RECURSIVE lineage(id) AS(
    VALUES(new.parent) UNION SELECT n.parent FROM node n JOIN lineage l ON n.id=l.id WHERE n.parent IS NOT NULL
   )
   SELECT id FROM node WHERE parent IS NULL AND id IN(SELECT id FROM lineage)
  )
 END;
END;
"#;

#[cfg(windows)]
pub(super) fn bulk_insert(
    tx: &rusqlite::Transaction<'_>,
    parent: RowId,
    insert: impl FnOnce() -> Result<usize>,
) -> Result<usize> {
    // These rows share a proven parent. Drop the private TEMP trigger within
    // the transaction so SQLite can stream the INSERT SELECT.
    bump_ancestor_epoch(tx, parent)?;
    tx.execute_batch("DROP TRIGGER temp.size_insert").map_err(err)?;
    let count = insert()?;
    // Rollback restores the trigger on error. On success, invalidate work
    // admitted after the first bump as well.
    tx.execute_batch(SIZE_INSERT_TRIGGER).map_err(err)?;
    bump_ancestor_epoch(tx, parent)?;
    Ok(count)
}

#[cfg(windows)]
fn bump_ancestor_epoch(tx: &rusqlite::Transaction<'_>, parent: RowId) -> Result<()> {
    tx.execute("WITH RECURSIVE lineage(id) AS(
         VALUES(?1) UNION SELECT n.parent FROM node n JOIN lineage l ON n.id=l.id WHERE n.parent IS NOT NULL
     )
     UPDATE folder_size_epoch SET value=min(value+1,9223372036854775807)
     WHERE root IN(SELECT id FROM lineage)", [parent.0]).map_err(err)?;
    Ok(())
}

const CANDIDATES_SQL: &str = r#"SELECT id,volume,object,path FROM node
    WHERE parent=?1 AND id>?2 AND dir=1 AND link=0 AND available=1
    ORDER BY id LIMIT ?3"#;
#[cfg(test)]
const VALIDATE_PENDING_SQL:&str="SELECT EXISTS(SELECT 1 FROM node INDEXED BY node_object_parent WHERE parent=?1 AND volume=?2 AND object=?3 AND path=?4 AND available=1 AND dir=1 AND link=0)";
const NESTED_PENDING_SQL: &str = r#"
    WITH RECURSIVE ancestors(id, parent, target) AS (
        SELECT id, parent, id FROM node INDEXED BY node_directory_event_path
        WHERE dir=1 AND path=?4 AND volume=?2 AND object=?3 AND available=1 AND link=0
        UNION
        SELECT n.id, n.parent, a.target FROM node n JOIN ancestors a ON n.id=a.parent
        WHERE a.id<>?1 AND n.dir=1 AND n.link=0 AND n.available=1
    )
    SELECT target FROM ancestors WHERE id=?1 AND id<>target LIMIT 1
"#;
impl Catalog {
    pub(crate) fn folder_size_validate_pending(&self,panel:u64,expected:&LocatedFile,target:&LocatedFile)->Result<(super::projection_reuse::PendingTargetValidity,super::projection_reuse::PendingTargetValidity)> {
        let root=self.root(panel)?;let entry=self.entry(root)?;
        let root_available:bool=self.db.query_row("SELECT available=1 FROM node WHERE id=?1",[root.0],|r|r.get(0)).map_err(err)?;
        if !root_available || entry.file!=*expected || !entry.is_dir || entry.is_link {
            return Err("Folder-size pending root changed".into());
        }
        let sql = if target.path.parent() == Some(entry.file.path.as_path()) {
            "SELECT id FROM node INDEXED BY node_object_parent WHERE parent=?1 AND volume=?2 AND object=?3 AND path=?4 AND available=1 AND dir=1 AND link=0 LIMIT 1"
        } else {
            NESTED_PENDING_SQL
        };
        let row: i64 = self.db.query_row(sql,
            params![root.0,target.id.volume as i64,target.id.object as i64,raw(&target.path)],|r|r.get(0))
            .optional().map_err(err)?.ok_or("Folder-size pending target changed or unavailable")?;
        let clock=self.folder_size_clock();
        let target=clock.retain_target(RowId(row)).ok_or("Folder-size target validation capacity unavailable")?;
        let root_policy=clock.retain_target(RowId(-root.0)).ok_or("Folder-size root validation capacity unavailable")?;
        Ok((target,root_policy))
    }

    pub(crate) fn folder_size_clock(&self) -> super::projection_reuse::SizeClock {
        self.projection_reuse.folder_size_epoch()
    }
    pub(crate) fn folder_size_candidates(&self, panel: u64, expected: &LocatedFile, after: i64)
        -> Result<crate::service::FolderSizePage> {
        if after < 0 {return Err("Invalid folder-size cursor".into());}
        let root = self.root(panel)?;
        let entry = self.entry(root)?;
        if entry.file != *expected || !entry.is_dir || entry.is_link {
            return Err("Folder-size root changed or is a reparse point".into());
        }
        let mut statement = self.db.prepare(CANDIDATES_SQL).map_err(err)?;
        let rows = statement.query_map(params![root.0, after, crate::folder_size::BATCH_LIMIT as i64], |r| {
            Ok((r.get::<_, i64>(0)?, LocatedFile { id: FileId {
                volume: r.get::<_, i64>(1)? as u64, object: r.get::<_, i64>(2)? as u64 },
                path: path(r.get(3)?) }))
        }).map_err(err)?.collect::<std::result::Result<Vec<_>, _>>().map_err(err)?;
        let next = rows.last().map_or(after, |(id, _)| *id);
        let done = rows.len() < crate::folder_size::BATCH_LIMIT;
        Ok(crate::service::FolderSizePage { after: next, done,
            directories: rows.into_iter().map(|(_, file)| file).collect() })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn candidate_sql_keyset_is_bounded_rooted_and_excludes_links() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE node(id INTEGER PRIMARY KEY,parent INTEGER,volume INTEGER,object INTEGER,path BLOB,dir INTEGER,link INTEGER,available INTEGER);").unwrap();
        for id in 2..145 {db.execute("INSERT INTO node VALUES(?1,1,7,?1,x'61',1,0,1)",[id]).unwrap();}
        db.execute_batch("INSERT INTO node VALUES(200,999,7,200,x'62',1,0,1),(201,1,7,201,x'63',1,1,1),(202,1,7,202,x'64',0,0,1),(203,1,7,203,x'65',1,0,0);").unwrap();
        let mut cursor = 0; let mut found = Vec::new();
        loop {
            let mut s = db.prepare(CANDIDATES_SQL).unwrap();
            let ids = s.query_map(params![1,cursor,64], |r|r.get::<_,i64>(0)).unwrap().map(|r|r.unwrap()).collect::<Vec<_>>();
            assert!(ids.len() <= 64);
            let Some(last) = ids.last().copied() else {break;};
            assert!(last > cursor); cursor = last; found.extend(ids);
        }
        assert_eq!(found,(2..145).collect::<Vec<i64>>());
    }
    #[test]
    fn semantic_epoch_ignores_provenance_and_directory_allocation_but_survives_rollback() {
        let db=Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE node(id INTEGER PRIMARY KEY,parent INTEGER,path BLOB,volume INTEGER,object INTEGER,dir INTEGER,link INTEGER,size INTEGER,modified INTEGER,available INTEGER,state TEXT,details TEXT);").unwrap();
        let reuse=super::super::projection_reuse::Reuse::install(&db).unwrap();
        let clock=reuse.folder_size_epoch();
        db.execute("INSERT INTO node VALUES(1,NULL,x'61',7,1,1,0,0,10,1,?1,'{}')",["\"Complete\""]).unwrap();
        let before=clock.current(RowId(1)).unwrap();
        db.execute("UPDATE node SET details=?1,size=4096 WHERE id=1",[r#"{"verification":"HandleVerified","accessed_ms":100,"attributes":16,"created_ms":3}"#]).unwrap();
        assert_eq!(clock.current(RowId(1)).unwrap(),before);
        db.execute_batch("BEGIN; UPDATE node SET modified=11 WHERE id=1;").unwrap();
        assert!(clock.current(RowId(1)).unwrap()>before);
        db.execute_batch("ROLLBACK;").unwrap();
        assert!(clock.current(RowId(1)).unwrap()>before,"rollback must not alias a previously admitted measurement epoch");
        db.execute("INSERT INTO node VALUES(2,NULL,x'62',7,2,1,0,0,10,1,?1,'{}')",["\"Complete\""]).unwrap();
        let a=clock.current(RowId(1));
        db.execute_batch("UPDATE node SET modified=11 WHERE id=2; DELETE FROM node WHERE id=2;").unwrap();
        assert_eq!(clock.current(RowId(1)),a);assert!(clock.current(RowId(2)).is_none());
    }

    #[test]
    fn insert_updates_only_its_catalog_root_for_direct_and_nested_members() {
        let catalog = Catalog::open(Path::new(":memory:")).unwrap();
        let insert = |id: i64, parent: Option<i64>, directory: bool| {
            let name = format!("entry-{id}");
            catalog.db.execute(
                "INSERT INTO node(id,parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state)
                 VALUES(?1,?2,?3,?3,?4,?4,'',1,?1,?5,0,0,0,?6)",
                params![id, parent, id.to_le_bytes().as_slice(), name, directory, state_text(&LoadState::Unknown)],
            ).unwrap();
        };
        let epoch = |id: i64| {
            catalog.db.query_row("SELECT value FROM folder_size_epoch WHERE root=?", [id],
                |row| row.get::<_, i64>(0)).optional().unwrap()
        };

        insert(1, None, true);
        insert(2, None, true);
        insert(3, Some(1), true);
        assert_eq!((epoch(1), epoch(2), epoch(3)), (Some(2), Some(1), None));
        insert(4, Some(3), true);
        insert(5, Some(4), false);
        insert(6, Some(2), false);
        assert_eq!((epoch(1), epoch(2), epoch(4)), (Some(4), Some(2), None));
    }
}

#[cfg(test)]
mod pending_validation_tests {
    use super::*;
    fn fixture()->Connection {
        let db=Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE node(id INTEGER PRIMARY KEY,parent INTEGER,volume INTEGER,object INTEGER,path BLOB,dir INTEGER,link INTEGER,available INTEGER);CREATE INDEX node_object_parent ON node(volume,object,parent);INSERT INTO node VALUES(2,1,7,22,x'6100',1,0,1);").unwrap();db
    }
    fn allowed(db:&Connection,parent:i64,volume:i64,object:i64,path:&[u8])->bool {
        db.query_row(VALIDATE_PENDING_SQL,params![parent,volume,object,path],|r|r.get(0)).unwrap()
    }
    #[test]
    fn pending_exact_validation_is_independent_of_viewport_and_rejects_identity_changes(){
        let db=fixture();
        // No UI projection/cache table: acceptance depends on actor catalog identity.
        assert!(allowed(&db,1,7,22,&[97,0]));
        for (p,v,o,b) in [(9,7,22,vec![97,0]),(1,8,22,vec![97,0]),(1,7,23,vec![97,0]),(1,7,22,vec![98,0])] {
            assert!(!allowed(&db,p,v,o,&b));
        }
    }
    #[test]
    fn pending_validation_rejects_deleted_unavailable_link_and_file(){
        for update in ["UPDATE node SET available=0","UPDATE node SET link=1","UPDATE node SET dir=0","DELETE FROM node","UPDATE node SET parent=9","UPDATE node SET object=23"] {
            let db=fixture();db.execute_batch(update).unwrap();assert!(!allowed(&db,1,7,22,&[97,0]),"{update}");
        }
    }
    #[test]
    fn pending_validation_uses_identity_index_not_candidate_paging(){
        let db=fixture();
        let detail:String=db.query_row(&format!("EXPLAIN QUERY PLAN {VALIDATE_PENDING_SQL}"),params![1i64,7i64,22i64,&[97u8,0][..]],|r|r.get(3)).unwrap();
        // The outer SELECT can be a constant row; inspect every plan row instead.
        let mut stmt=db.prepare(&format!("EXPLAIN QUERY PLAN {VALIDATE_PENDING_SQL}")).unwrap();
        let plans=stmt.query_map(params![1i64,7i64,22i64,&[97u8,0][..]],|r|r.get::<_,String>(3)).unwrap().map(|r|r.unwrap()).collect::<Vec<_>>();
        assert!(plans.iter().any(|v|v.contains("SEARCH node USING INDEX node_object_parent")),"{detail:?} {plans:?}");
        assert!(!plans.iter().any(|v|v.contains("SCAN node")));
    }
}
