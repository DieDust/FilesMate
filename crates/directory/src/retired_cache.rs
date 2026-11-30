//! Actor-owned, bounded slices for oversized disposable navigation caches.
//! Retired roots are never reusable. The process DB's 512 MiB ceiling still
//! applies; this backlog is not part of the 24 MiB reusable-cache allowance.
use super::*;
pub(super) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS retired_navigation(root INTEGER PRIMARY KEY REFERENCES node ON DELETE CASCADE,cursor INTEGER NOT NULL);";
const MAX_RETIRED_ROOTS: i64 = 16;
const SLICE_ROWS: i64 = 256;
impl Catalog {
    pub(super) fn retire_oversized(&self, root: i64) -> Result<()> {
        if self.db.query_row("SELECT EXISTS(SELECT 1 FROM panel WHERE root=?)",[root],|r|r.get::<_,bool>(0)).map_err(err)? { return Ok(()); }
        // Retain the old synchronous fallback only at a finite backlog limit.
        // Never silently grow the queue or relax SQLite's storage ceiling.
        if self.db.query_row("SELECT count(*) FROM retired_navigation",[],|r|r.get::<_,i64>(0)).map_err(err)? >= MAX_RETIRED_ROOTS {
            self.db.execute("DELETE FROM node WHERE id=(SELECT min(root) FROM retired_navigation) AND NOT EXISTS(SELECT 1 FROM panel WHERE root=node.id)",[]).map_err(err)?;
            if self.db.query_row("SELECT count(*) FROM retired_navigation",[],|r|r.get::<_,i64>(0)).map_err(err)? >= MAX_RETIRED_ROOTS { return Err("retired cache backlog has an active owner".into()); }
        }
        self.db.execute("INSERT OR IGNORE INTO retired_navigation SELECT ?1,?1 WHERE EXISTS(SELECT 1 FROM node WHERE id=?1 AND parent IS NULL) AND NOT EXISTS(SELECT 1 FROM panel WHERE root=?1)",[root]).map_err(err)?;
        Ok(())
    }

    /// One transaction, at most 256 leaf nodes, then return to command handling.
    /// A directory is deleted only when childless, so cascades cannot expand the
    /// node budget. Its parent pointer is the DFS return cursor; no tree Vec.
    pub(crate) fn cleanup_retired_slice(&self) -> Result<bool> {
        use std::sync::{Arc,atomic::{AtomicBool,Ordering}};
        let yielded=Arc::new(AtomicBool::new(false));let observed=yielded.clone();
        let start=std::time::Instant::now();
        // Row limits alone do not bound SQLite foreign-key lookups against
        // other panels. Yield the whole transaction instead of adding indexes
        // whose standalone measurements regressed publication/deletion cost.
        self.db.progress_handler(500,Some(move||start.elapsed()>=std::time::Duration::from_millis(8) && !observed.swap(true,Ordering::AcqRel))).map_err(err)?;
        struct Reset<'a>(&'a Connection);
        impl Drop for Reset<'_>{fn drop(&mut self){let _=self.0.progress_handler(0,None::<fn()->bool>);}}
        let _reset=Reset(&self.db);
        let result=self.cleanup_retired_slice_inner();
        match result {Err(_) if yielded.load(Ordering::Acquire)=>Ok(false),other=>other}
    }
    fn cleanup_retired_slice_inner(&self) -> Result<bool> {
        let Some((root,cursor))=self.db.query_row("SELECT root,cursor FROM retired_navigation ORDER BY root LIMIT 1",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional().map_err(err)? else { return Ok(false); };
        let _timing=fm_contracts::directory_timing::Span::new("navigation_cache_cleanup_slice",Path::new(""));
        let tx=self.db.unchecked_transaction().map_err(err)?;
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM panel WHERE root=?)",[root],|r|r.get::<_,bool>(0)).map_err(err)? { return Err("refusing to clean an active retired root".into()); }
        if !tx.query_row("WITH RECURSIVE lineage(id) AS(VALUES(?1) UNION SELECT n.parent FROM node n JOIN lineage l ON n.id=l.id WHERE n.parent IS NOT NULL) SELECT EXISTS(SELECT 1 FROM lineage WHERE id=?2)",params![cursor,root],|r|r.get::<_,bool>(0)).map_err(err)? { return Err("retired cursor is outside its root".into()); }
        let removed=tx.execute("DELETE FROM node WHERE id IN(SELECT n.id FROM node n WHERE n.parent=?1 AND n.dir=0 AND NOT EXISTS(SELECT 1 FROM node child WHERE child.parent=n.id) LIMIT ?2)",params![cursor,SLICE_ROWS]).map_err(err)?;
        if removed==0 {
            let child=tx.query_row("SELECT id FROM node WHERE parent=? ORDER BY id LIMIT 1",[cursor],|r|r.get::<_,i64>(0)).optional().map_err(err)?;
            if let Some(child)=child {
                tx.execute("UPDATE retired_navigation SET cursor=? WHERE root=?",params![child,root]).map_err(err)?;
            } else {
                let parent=tx.query_row("SELECT parent FROM node WHERE id=?",[cursor],|r|r.get::<_,Option<i64>>(0)).map_err(err)?;
                if cursor!=root {
                    let parent=parent.ok_or("retired cursor lost its parent")?;
                    tx.execute("UPDATE retired_navigation SET cursor=? WHERE root=?",params![parent,root]).map_err(err)?;
                }
                tx.execute("DELETE FROM node WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM node child WHERE child.parent=?1)",[cursor]).map_err(err)?;
            }
        }
        tx.commit().map_err(err)?;
        Ok(true)
    }
}

#[cfg(test)] mod tests {
    use super::*;
    fn sample()->(Catalog,RowId) {
        let c=Catalog::open(Path::new(":memory:")).unwrap();
        let entries=(0..700).map(|i|sort_metadata_tests::entry(i+2,PathBuf::from(format!("E:/retired/file-{i}.txt")),false)).collect::<Vec<_>>();
        let root=sort_metadata_tests::seed(&c,Path::new("E:/retired"),&entries);
        c.set_state(root,LoadState::Complete).unwrap();
        *c.navigation_roots.borrow_mut()=navigation_cache_policy::Roots::with_limits(16,128*1024);
        (c,root)
    }
    fn count(c:&Catalog)->i64 {c.db.query_row("SELECT count(*) FROM node",[],|r|r.get(0)).unwrap()}
    fn finish(c:&Catalog) {for _ in 0..100 {if !c.cleanup_retired_slice().unwrap(){return;}} panic!("cleanup failed to converge");}
    #[test] fn retired_cache_slices_are_bounded_and_eventually_remove_only_old_root() {
        let(mut c,root)=sample();c.project(1,&ViewOptions::default(),None,0).unwrap();c.close_panel(1).unwrap();
        assert_eq!(count(&c),701);assert_eq!(c.navigation_roots.borrow().usage(),(0,0));
        let new=c.open_panel_entry(2,&sort_metadata_tests::entry(1,"E:/retired".into(),true)).unwrap();
        assert_ne!(new,root,"retired content must never revive on fast back navigation");
        assert_eq!(c.project(2,&ViewOptions::default(),None,0).unwrap().0,0);
        let mut before=count(&c);
        while c.cleanup_retired_slice().unwrap(){let now=count(&c);assert!(before-now<=256);before=now;assert_eq!(c.root(2).unwrap(),new);}
        assert_eq!(count(&c),1);assert!(c.entry(root).is_err());
        assert_eq!(c.db.query_row("SELECT count(*) FROM pragma_foreign_key_check",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    #[test] fn retired_cache_shared_panel_and_corrupt_cursor_are_protected() {
        let(c,root)=sample();c.open_panel_entry(2,&sort_metadata_tests::entry(1,"E:/retired".into(),true)).unwrap();
        c.close_panel(1).unwrap();assert!(!c.cleanup_retired_slice().unwrap());assert_eq!(count(&c),701);
        c.close_panel(2).unwrap();let new=c.open_panel_entry(3,&sort_metadata_tests::entry(3,"E:/other".into(),true)).unwrap();
        c.db.execute("UPDATE retired_navigation SET cursor=? WHERE root=?",params![new.0,root.0]).unwrap();
        let before=count(&c);assert!(c.cleanup_retired_slice().unwrap_err().contains("outside"));assert_eq!(count(&c),before);assert_eq!(c.root(3).unwrap(),new);
        c.db.execute("UPDATE retired_navigation SET cursor=? WHERE root=?",params![root.0,root.0]).unwrap();finish(&c);assert!(c.entry(new).is_ok());
    }
    #[test] fn retired_cache_failed_chunk_rolls_back_cursor_and_membership() {
        let(c,root)=sample();c.close_panel(1).unwrap();
        c.db.execute_batch("CREATE TEMP TRIGGER deny_cleanup BEFORE DELETE ON node BEGIN SELECT RAISE(ABORT,'test cleanup failure'); END;").unwrap();
        assert!(c.cleanup_retired_slice().is_err());assert_eq!(count(&c),701);
        assert_eq!(c.db.query_row("SELECT cursor FROM retired_navigation",[],|r|r.get::<_,i64>(0)).unwrap(),root.0);
        c.db.execute_batch("DROP TRIGGER deny_cleanup").unwrap();finish(&c);assert_eq!(count(&c),0);
    }
    #[test] fn retired_cache_leaf_cursor_handles_nested_directories_and_empty_nodes() {
        let(c,root)=sample();
        let branch=c.db.query_row("SELECT min(id) FROM node WHERE parent=?",[root.0],|r|r.get::<_,i64>(0)).unwrap();
        c.db.execute("UPDATE node SET dir=1 WHERE id=?",[branch]).unwrap();
        c.db.execute("UPDATE node SET parent=?1 WHERE parent=?2 AND id!=?1",params![branch,root.0]).unwrap();
        c.close_panel(1).unwrap();let mut before=count(&c);
        for _ in 0..100 {if !c.cleanup_retired_slice().unwrap(){break;}let now=count(&c);assert!(before-now<=256);before=now;}
        assert_eq!(count(&c),0);
    }
}
