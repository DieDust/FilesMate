//! Bounded speculative reads, with expansion publication in visible tree order.
use super::*;
// Keep the catalog usable by the existing standalone profiling examples as well.
const CLAIM_LIMIT:usize=4;
const REUSE_LIMIT: usize = 32;
// Only queued directories and their ancestors are visited, not every file in
// the tree. Prefer the current visible order (including the user's sort); a
// not-yet-projected child inherits its nearest visible parent's position.
// The current viewport's page wins actual IO claims AND ordered publication.
// Missing projections fall back to natural DFS; queued parents are always resolved
// before descendants. No work/membership is omitted when priorities change.
// Natural component order is the deterministic fallback before first projection.
const ORDERED_WORK: &str = "WITH RECURSIVE lineage(node,depth,id,parent,keypath,hops,seq) AS (
 SELECT w.node,w.depth,n.id,n.parent,n.key,0,v.seq FROM work w JOIN node n ON n.id=w.node
 LEFT JOIN visible v ON v.panel=w.panel AND v.node=n.id WHERE w.panel=?1
 UNION ALL SELECT l.node,l.depth,n.id,n.parent,n.key||char(1)||l.keypath,l.hops+1,coalesce(l.seq,v.seq)
 FROM lineage l JOIN node n ON n.id=l.parent LEFT JOIN visible v ON v.panel=?1 AND v.node=n.id
), ordered AS (
 SELECT l.node,l.depth,l.keypath,coalesce(l.seq,-1) AS position
 FROM lineage l WHERE parent IS NULL
 AND NOT EXISTS(SELECT 1 FROM lineage a JOIN work w ON w.panel=?1 AND w.node=a.id
                WHERE a.node=l.node AND a.id!=l.node)
)";
const DIRECT_WORK: &str = "WITH RECURSIVE ancestors(id) AS (
 SELECT id FROM node WHERE id IN(?2,?3,?4,?5)
 UNION SELECT n.parent FROM node n JOIN ancestors a ON n.id=a.id WHERE n.parent IS NOT NULL
), root_lineage(id) AS (
 SELECT root FROM panel WHERE id=?1
 UNION SELECT n.parent FROM node n JOIN root_lineage a ON n.id=a.id WHERE n.parent IS NOT NULL
)
SELECT w.node,w.depth FROM work w JOIN visible v ON v.panel=w.panel AND v.node=w.node
WHERE w.panel=?1 AND w.node NOT IN(SELECT id FROM ancestors)
AND NOT EXISTS(SELECT 1 FROM root_lineage WHERE id IN(?2,?3,?4,?5))
ORDER BY CASE WHEN v.seq>=?6 AND v.seq<?6+?7 THEN 0 ELSE 1 END,v.seq LIMIT 1";

impl Catalog {
    pub(crate) fn complete_expansion_work(&self, panel:u64, row:RowId, depth:i64, descend:bool)->Result<()> {
        // The delete, expansion and frontier insertion are one atomic queue transition.
        let tx=self.db.unchecked_transaction().map_err(err)?;
        self.finish_work(panel,row,depth,descend)?;
        tx.commit().map_err(err)
    }

    pub(crate) fn reuse_known_expansion_work(&self, panel:u64, claimed:&[RowId])->Result<usize> {
        self.reuse_known_expansion_work_at(panel,claimed,0)
    }
    pub(crate) fn reuse_known_expansion_work_at(&self, panel:u64, claimed:&[RowId],start:usize)->Result<usize> {
        if claimed.len()>CLAIM_LIMIT {return Err("directory claim budget exceeded".into());}
        let tx=self.db.unchecked_transaction().map_err(err)?;
        let mut count=0;
        // Yield between batches so even an already catalogued huge tree remains cancellable.
        'batch: while count < REUSE_LIMIT {
            let prefix = self.work_reuse_prefix(panel, start, REUSE_LIMIT - count)?;
            for (row, depth, known, has_subdirectories) in prefix {
                if claimed.contains(&row) || !known {
                    break 'batch;
                }
                self.finish_work(panel, row, depth, true)?;
                count += 1;
                // Removing a parent can reveal existing or newly queued work.
                // Recheck its ordering before consuming a later sibling.
                if has_subdirectories {
                    continue 'batch;
                }
            }
            break;
        }
        tx.commit().map_err(err)?;
        Ok(count)
    }

    pub(crate) fn next_unclaimed_work(&self, panel: u64, claimed: &[RowId]) -> Result<Option<(RowId, i64)>> {
        self.next_unclaimed_work_at(panel,claimed,0)
    }
    // A recursive name query projects a flat list. Its sort order is independent
    // of the order in which sibling directories are scanned. Seek the first
    // eligible work key instead of sorting every pending path for each read.
    // Keep both directions of the ancestor fence for refreshes and other tabs.
    pub(crate) fn next_search_work(&self, panel: u64, claimed: &[RowId]) -> Result<Option<(RowId, i64)>> {
        if claimed.len() > CLAIM_LIMIT { return Err("directory claim budget exceeded".into()); }
        let mut excluded = [-1i64; CLAIM_LIMIT];
        for (slot, row) in excluded.iter_mut().zip(claimed) { *slot = row.0; }
        self.db.prepare(
            "WITH RECURSIVE busy(id) AS (
                SELECT id FROM node WHERE id IN(?2,?3,?4,?5)
                UNION SELECT n.parent FROM node n JOIN busy b ON n.id=b.id WHERE n.parent IS NOT NULL
             )
             SELECT w.node,w.depth FROM work w
             WHERE w.panel=?1 AND w.node NOT IN(SELECT id FROM busy)
             AND NOT EXISTS(
                WITH RECURSIVE parents(id) AS (
                    SELECT parent FROM node WHERE id=w.node AND parent IS NOT NULL
                    UNION ALL SELECT n.parent FROM node n JOIN parents p ON n.id=p.id WHERE n.parent IS NOT NULL
                )
                SELECT 1 FROM parents p WHERE p.id IN(?2,?3,?4,?5)
                   OR EXISTS(SELECT 1 FROM work a WHERE a.panel=?1 AND a.node=p.id)
             )
             ORDER BY w.node LIMIT 1"
        ).map_err(err)?.query_row(
            params![panel as i64, excluded[0], excluded[1], excluded[2], excluded[3]],
            |r| Ok((RowId(r.get(0)?), r.get(1)?)),
        ).optional().map_err(err)
    }

    pub(crate) fn next_unclaimed_work_at(&self, panel:u64, claimed:&[RowId], start:usize)->Result<Option<(RowId,i64)>> {
        let start=i64::try_from(start).unwrap_or(i64::MAX).min(i64::MAX-DIRECTORY_PAGE as i64);
        // All claims are the existing four native IO reservations. No tree-sized vector.
        if claimed.len() > CLAIM_LIMIT { return Err("directory claim budget exceeded".into()); }
        let mut excluded = [-1i64; CLAIM_LIMIT];
        for (slot, row) in excluded.iter_mut().zip(claimed) { *slot = row.0; }
        if self.direct_visible_frontier(panel)? {
            return self.db.query_row(
                DIRECT_WORK,
                params![panel as i64, excluded[0], excluded[1], excluded[2], excluded[3], start, DIRECTORY_PAGE as i64],
                |r| Ok((RowId(r.get(0)?), r.get(1)?)),
            ).optional().map_err(err);
        }
        self.db.query_row(
            &format!("{ORDERED_WORK}, ancestors(id) AS(SELECT id FROM node WHERE id IN(?2,?3,?4,?5) UNION SELECT n.parent FROM node n JOIN ancestors a ON n.id=a.id WHERE n.parent IS NOT NULL)
             SELECT node,depth FROM ordered WHERE node NOT IN(SELECT id FROM ancestors)
             AND NOT EXISTS(SELECT 1 FROM lineage l WHERE l.node=ordered.node AND l.id IN(?2,?3,?4,?5)) ORDER BY CASE WHEN position>=?6 AND position<?6+?7 THEN 0 ELSE 1 END,position,keypath COLLATE FM_NATURAL,node LIMIT 1"),
            params![panel as i64, excluded[0], excluded[1], excluded[2], excluded[3],start,DIRECTORY_PAGE as i64],
            |r| Ok((RowId(r.get(0)?), r.get(1)?)),
        ).optional().map_err(err)
    }
    pub(super) fn next_ordered_work(&self,panel:u64)->Result<Option<(RowId,i64)>> {
        self.next_work_at(panel,0)
    }
    pub(crate) fn next_work_at(&self,panel:u64,start:usize)->Result<Option<(RowId,i64)>> {
        let start=i64::try_from(start).unwrap_or(i64::MAX).min(i64::MAX-DIRECTORY_PAGE as i64);
        self.db.query_row(&format!("{ORDERED_WORK} SELECT node,depth FROM ordered ORDER BY CASE WHEN position>=?6 AND position<?6+?7 THEN 0 ELSE 1 END,position,keypath COLLATE FM_NATURAL,node LIMIT 1"),
            params![panel as i64,-1,-1,-1,-1,start,DIRECTORY_PAGE as i64],|r|Ok((RowId(r.get(0)?),r.get(1)?))).optional().map_err(err)
    }

    fn direct_visible_frontier(&self, panel: u64) -> Result<bool> {
        // Visible siblings already have the complete user's sort order.
        // Filtered/unprojected work still needs the normal lineage comparator.
        self.db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM work w JOIN panel p ON p.id=w.panel
                JOIN node n ON n.id=w.node LEFT JOIN visible v ON v.panel=w.panel AND v.node=w.node
                WHERE w.panel=?1 AND (n.parent IS NOT p.root OR v.seq IS NULL))",
            [panel as i64], |r| r.get(0),
        ).map_err(err)
    }

    fn work_reuse_prefix(&self, panel: u64, start: usize, limit: usize) -> Result<Vec<(RowId, i64, bool, bool)>> {
        let start = i64::try_from(start).unwrap_or(i64::MAX).min(i64::MAX - DIRECTORY_PAGE as i64);
        let sql = format!("{ORDERED_WORK}
            SELECT o.node,o.depth,n.available=1 AND n.link=0 AND n.state IN(?4,?5),
                   EXISTS(SELECT 1 FROM node child WHERE child.parent=o.node AND child.dir=1)
              FROM ordered o JOIN node n ON n.id=o.node
             ORDER BY CASE WHEN position>=?2 AND position<?2+?3 THEN 0 ELSE 1 END,position,keypath COLLATE FM_NATURAL,o.node
             LIMIT ?6");
        let mut stmt = self.db.prepare(&sql).map_err(err)?;
        let rows = stmt.query_map(
            params![panel as i64, start, DIRECTORY_PAGE as i64,
                state_text(&LoadState::Complete), state_text(&LoadState::Empty), limit as i64],
            |r| Ok((RowId(r.get(0)?), r.get(1)?, r.get(2)?, r.get(3)?)),
        ).map_err(err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_frontier_prefers_the_visible_page_and_respects_claimed_descendants() {
        let sample = super::super::tests::Sample::new();
        let path = sample.root();
        fs::create_dir_all(path.join("a/inside")).unwrap();
        fs::create_dir(path.join("b")).unwrap();
        fs::create_dir(path.join("c")).unwrap();
        let mut c = sample.catalog();
        let root = c.open_panel(1, &path).unwrap();
        c.scan(root, &Cancel::default()).unwrap();
        let id = |c: &Catalog, name: &str| RowId(c.db.query_row(
            "SELECT id FROM node WHERE name=?1", [name], |r| r.get(0)
        ).unwrap());
        let a = id(&c, "a");
        c.scan(a, &Cancel::default()).unwrap();
        let inside = id(&c, "inside");
        let first = id(&c, "c");
        c.enqueue_expansion(1, root, Expansion::All).unwrap();
        c.finish_work(1, root, -1, true).unwrap();
        let options = ViewOptions { descending: true, ..ViewOptions::default() };
        c.project(1, &options, None, 0).unwrap();
        assert!(c.direct_visible_frontier(1).unwrap());
        assert_eq!(c.next_unclaimed_work_at(1, &[], 2).unwrap(), Some((a, -1)));
        assert_eq!(c.next_unclaimed_work_at(1, &[inside], 2).unwrap(), Some((first, -1)));
        assert_eq!(c.next_unclaimed_work_at(1, &[root], 2).unwrap(), None);
    }

    #[test]
    fn frontier_follows_visible_sort_and_descends_before_later_siblings() {
        let sample=super::super::tests::Sample::new();let path=sample.root();
        fs::create_dir_all(path.join("a/deep/leaf")).unwrap();fs::create_dir(path.join("b")).unwrap();
        let mut c=sample.catalog();let root=c.open_panel(1,&path).unwrap();
        c.scan(root,&Cancel::default()).unwrap();c.enqueue_expansion(1,root,Expansion::All).unwrap();
        c.finish_work(1,root,-1,true).unwrap();
        c.project(1,&ViewOptions::default(),None,0).unwrap();
        let(a,depth)=c.next_work(1).unwrap().unwrap();assert_eq!(c.entry(a).unwrap().file.path,path.join("a"));
        c.scan(a,&Cancel::default()).unwrap();c.finish_work(1,a,depth,true).unwrap();
        let(deep,_)=c.next_work(1).unwrap().unwrap();assert_eq!(c.entry(deep).unwrap().file.path,path.join("a/deep"));
        // Already scanned later siblings must not leap over the visible frontier.
        let b=c.db.query_row("SELECT id FROM node WHERE parent=? AND name='b'",[root.0],|r|r.get::<_,i64>(0)).unwrap();
        c.scan(RowId(b),&Cancel::default()).unwrap();
        assert_eq!(c.reuse_known_expansion_work(1,&[]).unwrap(),0);
        assert!(!c.expanded(1,RowId(b)).unwrap());
        // A changed visible sort wins over ingestion / native enumeration order.
        c.enqueue_expansion(1,root,Expansion::All).unwrap();c.finish_work(1,root,-1,true).unwrap();
        let mut options=ViewOptions::default();options.descending=true;
        c.project(1,&options,None,0).unwrap();
        assert_eq!(c.next_work(1).unwrap().unwrap().0,RowId(b));
    }
    #[test]
    fn claims_skip_only_active_reads_without_losing_the_work() {
        let sample=super::super::tests::Sample::new();
        let path=sample.root();
        for name in ["a", "b", "c"] { fs::create_dir(path.join(name)).unwrap(); }
        let mut c=sample.catalog();let root=c.open_panel(1,&path).unwrap();
        c.scan(root,&Cancel::default()).unwrap();c.enqueue_expansion(1,root,Expansion::All).unwrap();
        c.finish_work(1,root,-1,true).unwrap();
        let first=c.next_unclaimed_work(1,&[]).unwrap().unwrap();
        let second=c.next_unclaimed_work(1,&[first.0]).unwrap().unwrap();
        assert_ne!(first.0,second.0);
        let third=c.next_unclaimed_work(1,&[first.0,second.0]).unwrap().unwrap();
        assert!(c.next_unclaimed_work(1,&[first.0,second.0,third.0]).unwrap().is_none());
        assert_eq!(c.next_work(1).unwrap(),Some(first));
        c.finish_work(1,second.0,second.1,false).unwrap();
        assert_eq!(c.next_unclaimed_work(1,&[first.0]).unwrap(),Some(third));
    }

    #[test]
    fn refresh_does_not_read_ancestors_and_descendants_concurrently() {
        let sample=super::super::tests::Sample::new();let path=sample.root();
        fs::create_dir_all(path.join("a/deep")).unwrap();fs::create_dir(path.join("b")).unwrap();
        let mut c=sample.catalog();let root=c.open_panel(1,&path).unwrap();
        c.scan(root,&Cancel::default()).unwrap();c.enqueue_expansion(1,root,Expansion::All).unwrap();
        while let Some((row,depth))=c.next_work(1).unwrap(){c.scan(row,&Cancel::default()).unwrap();c.finish_work(1,row,depth,true).unwrap();}
        c.refresh_queue(1).unwrap();
        assert!(c.next_unclaimed_work(1,&[root]).unwrap().is_none());
        assert!(c.next_search_work(1, &[root]).unwrap().is_none());
        c.finish_work(1,root,1,false).unwrap();let first=c.next_work(1).unwrap().unwrap();
        let other=c.next_unclaimed_work(1,&[first.0]).unwrap().unwrap();
        assert!(!c.contains(first.0,other.0).unwrap());
        c.db_enqueue_refresh(1,root).unwrap();
        assert!(c.next_unclaimed_work(1,&[first.0]).unwrap().is_none());
        assert!(c.next_search_work(1, &[first.0]).unwrap().is_none());
        c.finish_work(1,root,0,false).unwrap();
        assert_eq!(c.next_unclaimed_work(1,&[first.0]).unwrap(),Some(other));
        assert_eq!(c.next_search_work(1, &[first.0]).unwrap(), Some(other));
    }

    #[test]
    fn cached_work_yields_and_preserves_failed_unknown_and_link_directories() {
        let sample=super::super::tests::Sample::new();let path=sample.root();
        for n in 0..36 {fs::create_dir(path.join(format!("branch-{n}"))).unwrap();}
        let mut c=sample.catalog();let root=c.open_panel(1,&path).unwrap();
        c.enqueue_expansion(1,root,Expansion::All).unwrap();
        while let Some((row,depth))=c.next_work(1).unwrap(){c.scan(row,&Cancel::default()).unwrap();c.finish_work(1,row,depth,true).unwrap();}
        let ids=c.db.prepare("SELECT id FROM node WHERE parent=? ORDER BY key COLLATE FM_NATURAL DESC LIMIT 3").unwrap()
            .query_map([root.0],|r|Ok(RowId(r.get(0)?))).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap();
        let failure=LoadState::Failed("access denied fixture".into());
        c.set_state(ids[0],failure.clone()).unwrap();c.set_state(ids[1],LoadState::Unknown).unwrap();
        c.db.execute("UPDATE node SET link=1 WHERE id=?",[ids[2].0]).unwrap();
        c.enqueue_expansion(1,root,Expansion::All).unwrap();
        assert_eq!(c.reuse_known_expansion_work(1,&[]).unwrap(),32);
        assert_eq!(c.reuse_known_expansion_work(1,&[]).unwrap(),2);
        assert_eq!(c.reuse_known_expansion_work(1,&[]).unwrap(),0);
        assert_eq!(c.state(ids[0]).unwrap(),failure);
        assert_eq!(c.state(ids[1]).unwrap(),LoadState::Unknown);
        let remaining=c.db.query_row("SELECT count(*) FROM work WHERE panel=1",[],|r|r.get::<_,usize>(0)).unwrap();
        assert_eq!(remaining,3,"failed, unknown and link directories still require real handling");
    }
}


#[cfg(test)]
mod refresh_intent_tests {
    use super::*;
    #[test]
    fn exact_metadata_resync_and_watcher_overflow_never_expand_collapsed_nodes() {
        let sample=super::super::tests::Sample::new();let path=sample.root();
        fs::create_dir(path.join("folder")).unwrap();
        fs::write(path.join("folder/leaf.txt"),b"owned refresh intent").unwrap();
        let mut c=sample.catalog();let root=c.open_panel(1,&path).unwrap();
        c.enqueue_expansion(1,root,Expansion::All).unwrap();
        while let Some((row,depth))=c.next_work(1).unwrap() {
            c.scan(row,&Cancel::default()).unwrap();
            c.complete_expansion_work(1,row,depth,true).unwrap();
        }
        c.project(1,&ViewOptions::default(),None,0).unwrap();
        let folder=c.page(1,0).unwrap().into_iter().find(|r|r.entry.is_dir).unwrap().id;
        c.enqueue_expansion(1,folder,Expansion::Collapse).unwrap();
        assert!(!c.expanded(1,folder).unwrap());
        for exact_metadata in [true,false] {
            if exact_metadata {c.resync_queue(1).unwrap();}
            else {c.db_enqueue_refresh(1,folder).unwrap();}
            let mut reads=0;
            while let Some((row,depth))=c.next_work(1).unwrap() {
                assert_eq!(depth,0,"background reads must carry no expansion intent");
                c.scan(row,&Cancel::default()).unwrap();
                c.complete_expansion_work(1,row,depth,true).unwrap();reads+=1;
            }
            assert!(reads>0);assert!(!c.expanded(1,folder).unwrap());
            assert_eq!(c.project(1,&ViewOptions::default(),None,0).unwrap().0,1);
        }
        c.refresh_queue(1).unwrap();
        while let Some((row,depth))=c.next_work(1).unwrap() {
            assert_eq!(depth,0);c.complete_expansion_work(1,row,depth,true).unwrap();
        }
        assert!(!c.expanded(1,folder).unwrap());
        // An explicit user expansion still opens that same directory.
        c.enqueue_expansion(1,folder,Expansion::Depth(1)).unwrap();
        let(row,depth)=c.next_work(1).unwrap().unwrap();assert_eq!(depth,1);
        c.complete_expansion_work(1,row,depth,true).unwrap();
        assert!(c.expanded(1,folder).unwrap());
        assert_eq!(c.project(1,&ViewOptions::default(),None,0).unwrap().0,2);
    }
}

/// Same queue SQL, reusable inside the directory publication transaction.
pub(super) fn finish_work_in(db:&Connection,panel:u64,id:RowId,depth:i64,descend:bool)->Result<()> {
        let _timing=fm_contracts::directory_timing::Span::new("finish_work",std::path::Path::new(""));
        db
            .execute(
                "DELETE FROM work WHERE panel=? AND node=?",
                params![panel as i64, id.0],
            )
            .map_err(err)?;
        // Depth zero is a refresh/metadata read, not a user expansion intent.
        // Keep collapsed nodes collapsed when an exact-sort recovery or watcher
        // overflow scans their cached children.
        if depth != 0 {
            db
                .execute(
                    "INSERT OR IGNORE INTO expanded VALUES(?,?)",
                    params![panel as i64, id.0],
                )
                .map_err(err)?;
        }
        if descend && (depth < 0 || depth > 1) {
            db.execute("INSERT OR IGNORE INTO work SELECT ?,id,? FROM node WHERE parent=? AND dir=1 AND available=1",params![panel as i64,if depth<0{-1}else{depth-1},id.0]).map_err(err)?;
        }
        Ok(())
}
