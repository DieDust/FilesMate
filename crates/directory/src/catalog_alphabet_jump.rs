//! Keyset page for the directory actor's bounded alphabet continuation.
use super::*;
use crate::alphabet_jump::AlphabetPrefix;

pub(crate) const SLICE_ROWS:usize=256;
impl Catalog {
    pub(crate) fn alphabet_slice(&self, panel:u64,prefix:&mut AlphabetPrefix,
        should_yield:impl Fn()->bool)->Result<()> {
        step(&self.db,panel,prefix,should_yield)
    }
}
fn step(db:&Connection,panel:u64,prefix:&mut AlphabetPrefix,should_yield:impl Fn()->bool)->Result<()> {
    if prefix.positions().is_some()||should_yield(){return Ok(());}
    // visible(panel,seq) supplies ascending physical positions and an indexed seek,
    // preserving file/folder grouping, sort direction, filters and tree disclosure.
    let mut statement=db.prepare(
        "SELECT v.seq,n.name,n.dir,n.available FROM visible v JOIN node n ON n.id=v.node
         WHERE v.panel=?1 AND v.seq>?2 ORDER BY v.seq LIMIT ?3"
    ).map_err(err)?;
    let mut rows=statement.query(rusqlite::params![panel as i64,prefix.after,SLICE_ROWS as i64]).map_err(err)?;
    for _ in 0..SLICE_ROWS {
        if should_yield(){break;}
        let Some(row)=rows.next().map_err(err)? else{prefix.eof=true;break;};
        let seq:i64=row.get(0).map_err(err)?;
        if row.get::<_, bool>(3).map_err(err)? {
            let position=usize::try_from(seq).map_err(|_|"Invalid alphabet position")?;
            let name_ref=row.get_ref(1).map_err(err)?;
            let name=name_ref.as_str().map_err(|_|"Invalid alphabet name")?;
            prefix.record(name,position,row.get(2).map_err(err)?);
        }
        prefix.after=seq;
    }
    Ok(())
}


#[cfg(test)]mod tests{
    use super::*;
    #[test]
    fn sections_use_first_visible_position_in_each_order() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE node(id INTEGER PRIMARY KEY, name TEXT, kind TEXT, dir INTEGER, available INTEGER);
            CREATE TABLE visible(panel INTEGER,seq INTEGER,node INTEGER,PRIMARY KEY(panel,seq));
            INSERT INTO node VALUES(1,'Paper','txt',0,1),(2,'Programs','',1,1),
                (3,'历史','txt',0,1),(4,'2026项目','',1,1),(5,'Unavailable','txt',0,0);
            INSERT INTO visible VALUES(1,0,1),(1,1,2),(1,2,3),(1,3,4),
                (2,0,4),(2,1,3),(2,2,2),(2,3,1),(3,0,2),(3,1,4),(3,2,5);").unwrap();
        for (panel, expected) in [(1,(Some(0),Some(2),Some(3))), (2,(Some(2),Some(1),Some(0))), (3,(Some(0),None,Some(1)))] {
            let mut prefix = AlphabetPrefix::default();
            step(&db,panel,&mut prefix,||true).unwrap();
            assert!(prefix.positions().is_none());
            step(&db,panel,&mut prefix,||false).unwrap();
            let data = prefix.positions().unwrap().positions(crate::alphabet_jump::Scope::All);
            assert_eq!((data[15],data[11],data[26]),expected);
            assert_eq!(data[0],None);
            assert_eq!(data[20],None);
        }
        let mut prefix = AlphabetPrefix::default();
        step(&db,1,&mut prefix,||false).unwrap();
        let positions = prefix.positions().unwrap();
        assert_eq!(positions.positions(crate::alphabet_jump::Scope::Folders)[15], Some(1));
        assert_eq!(positions.positions(crate::alphabet_jump::Scope::Files)[15], Some(0));
    }

    #[test]
    fn large_projection_preserves_type_specific_positions_across_pages() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE node(id INTEGER PRIMARY KEY, name TEXT, kind TEXT, dir INTEGER, available INTEGER);
            CREATE TABLE visible(panel INTEGER,seq INTEGER,node INTEGER,PRIMARY KEY(panel,seq));
            WITH RECURSIVE rows(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM rows WHERE n < 4152)
            INSERT INTO node SELECT n, 'Download ' || n, 'txt', 0, 1 FROM rows;
            UPDATE node SET name='G-folder', kind='', dir=1 WHERE id=5;
            UPDATE node SET name='G-file.txt' WHERE id=4100;
            INSERT INTO visible SELECT 1, id-1, id FROM node;").unwrap();
        let mut prefix = AlphabetPrefix::default();
        for _ in 0..32 {
            step(&db, 1, &mut prefix, || false).unwrap();
            if let Some(sections) = prefix.positions() {
                assert_eq!(sections.positions(crate::alphabet_jump::Scope::Folders)[6], Some(4));
                assert_eq!(sections.positions(crate::alphabet_jump::Scope::Files)[6], Some(4099));
                return;
            }
        }
        panic!("multi-page alphabet scan did not settle");
    }
}
