//! Splice one disclosure into the last published, unfiltered directory order.
use super::*;

const MIN_ROWS: usize = 768;
const MAX_ROWS: usize = 65_536;
// The stamp and exact expanded-set check still guard the fast path. Checking
// a few thousand expanded folder IDs is cheaper than re-ranking every
// visible descendant in a directory with many open branches.
const MAX_OPEN_FOLDERS: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct BranchStamp {
    nodes: u64,
    data_version: i64,
}

pub(crate) struct BranchProjection {
    stamp: BranchStamp,
    row: RowId,
    how: Expansion,
    order: (SortKey, bool, EntryGrouping, bool),
    expanded: Vec<i64>,
    parent_index: i64,
    depth: i64,
    old_end: i64,
    old_total: i64,
}

fn sort_key(options: &ViewOptions) -> (SortKey, bool, EntryGrouping, bool) {
    (options.sort, options.descending, options.grouping, options.show_hidden)
}

fn supported(options: &ViewOptions) -> bool {
    options.query.is_none()
        && options.search.is_none()
        && options.index_directory.is_none()
        && options.filter.is_empty()
        && options.allowed_file_patterns.is_empty()
        && matches!(options.sort, SortKey::Name | SortKey::Type | SortKey::Extension
            | SortKey::Location | SortKey::FullPath | SortKey::NameLength | SortKey::Modified)
}

fn stamp(db: &Connection, nodes: u64) -> Option<BranchStamp> {
    if nodes == u64::MAX {
        return None;
    }
    let data_version = db.query_row("PRAGMA main.data_version", [], |row| row.get(0)).ok()?;
    Some(BranchStamp { nodes, data_version })
}

impl Catalog {
    pub(crate) fn branch_stamp(&self, options: &ViewOptions) -> Option<BranchStamp> {
        if !supported(options) {
            return None;
        }
        stamp(&self.db, self.projection_reuse.node_revision())
    }

    pub(crate) fn prepare_branch_projection(
        &self, panel: u64, root: RowId, row: RowId, how: Expansion, options: &ViewOptions,
        total: usize, published: BranchStamp,
    ) -> Option<BranchProjection> {
        if row == root || !matches!(how, Expansion::One | Expansion::Collapse)
            || !(MIN_ROWS..=MAX_ROWS).contains(&total) || self.branch_stamp(options) != Some(published)
        {
            return None;
        }
        let (parent_index, depth): (i64, i64) = self.db.query_row(
            "SELECT v.seq,v.depth FROM visible v JOIN node n ON n.id=v.node
             WHERE v.panel=?1 AND v.node=?2 AND n.available=1 AND n.dir=1 AND n.link=0",
            params![panel as i64, row.0], |row| Ok((row.get(0)?, row.get(1)?)),
        ).ok()?;
        let old_total = total as i64;
        if !(0..old_total).contains(&parent_index) {
            return None;
        }
        let old_end = if how == Expansion::Collapse {
            self.db.query_row(
                "SELECT seq FROM visible WHERE panel=?1 AND seq>?2 AND depth<=?3 ORDER BY seq LIMIT 1",
                params![panel as i64, parent_index, depth], |row| row.get(0),
            ).optional().ok()?.unwrap_or(old_total)
        } else {
            parent_index + 1
        };
        if !(parent_index + 1..=old_total).contains(&old_end) {
            return None;
        }
        let mut stmt = self.db.prepare(
            "SELECT e.node,v.seq FROM expanded e LEFT JOIN visible v ON v.panel=e.panel AND v.node=e.node
             WHERE e.panel=? ORDER BY e.node LIMIT ?",
        ).ok()?;
        let mut rows = stmt.query(params![panel as i64, MAX_OPEN_FOLDERS + 1]).ok()?;
        let mut expanded = Vec::new();
        let mut count = 0;
        let mut target_open = false;
        while let Some(entry) = rows.next().ok()? {
            count += 1;
            let id: i64 = entry.get(0).ok()?;
            let seq: Option<i64> = entry.get(1).ok()?;
            if count > MAX_OPEN_FOLDERS || (id != root.0 && seq.is_none()) {
                return None;
            }
            target_open |= id == row.0;
            if !seq.is_some_and(|index| how == Expansion::Collapse && (parent_index..old_end).contains(&index)) {
                expanded.push(id);
            }
        }
        if target_open != (how == Expansion::Collapse) {
            return None;
        }
        // The Windows flat Modified view uses the native comparator. A first
        // disclosure or last fold can change the unaffected siblings' ranks.
        if self.native_date_order(options).is_some() && expanded.iter().all(|&id| id == root.0) {
            return None;
        }
        if how == Expansion::One {
            expanded.push(row.0);
            expanded.sort_unstable();
        }
        Some(BranchProjection {
            stamp: published, row, how, order: sort_key(options), expanded, parent_index, depth, old_end, old_total,
        })
    }
}

impl BranchProjection {
    pub(crate) fn accepts_scan(&self, row: RowId, depth: i64, current: Option<BranchStamp>) -> bool {
        self.how == Expansion::One && self.row == row && depth == 1 && current == Some(self.stamp)
    }

    pub(crate) fn scan_committed(&mut self, current: BranchStamp) {
        if self.stamp.data_version == current.data_version {
            self.stamp = current;
        }
    }

    pub(super) fn apply(
        &self, db: &Connection, panel: u64, options: &ViewOptions, nodes: u64,
    ) -> rusqlite::Result<Option<usize>> {
        if !supported(options) || self.order != sort_key(options) || Some(self.stamp) != stamp(db, nodes) {
            return Ok(None);
        }
        let panel = panel as i64;
        let mut state = db.prepare("SELECT node FROM expanded WHERE panel=? ORDER BY node LIMIT ?")?;
        let mut rows = state.query(params![panel, self.expanded.len() + 1])?;
        for id in &self.expanded {
            if rows.next()?.map(|row| row.get::<_, i64>(0)).transpose()? != Some(*id) {
                return Ok(None);
            }
        }
        if rows.next()?.is_some() {
            return Ok(None);
        }
        let base_current: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM visible WHERE panel=?1 AND seq=?2 AND node=?3 AND depth=?4)",
            params![panel, self.parent_index, self.row.0, self.depth], |row| row.get(0),
        )?;
        if !base_current {
            return Ok(None);
        }

        let start = self.parent_index + 1;
        let removed = self.old_end - start;
        let added: i64 = if self.how == Expansion::One {
            db.query_row(
                "SELECT count(*) FROM node WHERE parent=?1 AND (?2 OR (coalesce(json_extract(details,'$.attributes'),0)&2)=0)",
                params![self.row.0, options.show_hidden], |r| r.get(0),
            )?
        } else {
            0
        };
        let delta = added - removed;
        let total = self.old_total + delta;
        if total > MAX_ROWS as i64 {
            return Ok(None);
        }

        let suffix_rows = self.old_total - self.old_end;
        let disjoint = delta.abs() >= suffix_rows;
        if removed != 0 && disjoint {
            db.execute("DELETE FROM visible WHERE panel=?1 AND seq>=?2 AND seq<?3",
                params![panel, start, self.old_end])?;
        }
        if delta != 0 && suffix_rows != 0 {
            if disjoint {
                // Wide branches leave every destination slot empty after the
                // deletion above. One direct rank update is enough.
                db.execute("UPDATE visible SET seq=seq+?3 WHERE panel=?1 AND seq>=?2",
                    params![panel, self.old_end, delta])?;
            } else {
                // Snapshot the source before writing overlapping ranks. Updating
                // each destination in place keeps the (panel,seq) key intact.
                db.execute(
                    "WITH suffix AS MATERIALIZED (
                         SELECT seq+?3 AS seq,node,depth FROM visible WHERE panel=?1 AND seq>=?2
                     ) INSERT INTO visible(panel,seq,node,depth)
                       SELECT ?1,seq,node,depth FROM suffix WHERE true
                       ON CONFLICT(panel,seq) DO UPDATE SET node=excluded.node,depth=excluded.depth",
                    params![panel, self.old_end, delta],
                )?;
            }
        }
        if added != 0 {
            let order = crate::view_projection::order_clause(options.sort, options.descending, options.grouping);
            let replace = if disjoint { "" }
                else { "ON CONFLICT(panel,seq) DO UPDATE SET node=excluded.node,depth=excluded.depth" };
            db.execute(
                &format!("INSERT INTO visible SELECT ?1,?2+row_number() OVER(ORDER BY {order})-1,id,?3
                    FROM node WHERE parent=?4 AND (?5 OR (coalesce(json_extract(details,'$.attributes'),0)&2)=0)
                    {replace}"),
                params![panel, start, self.depth + 1, self.row.0, options.show_hidden],
            )?;
        }
        if removed != 0 && !disjoint {
            db.execute("DELETE FROM visible WHERE panel=?1 AND seq>=?2", params![panel, total])?;
        }
        Ok(Some(total as usize))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert(c: &Catalog, parent: RowId, name: &str, dir: bool, hidden: bool) -> RowId {
        let details = serde_json::json!({"attributes": if hidden { 2 } else { 0 }}).to_string();
        let raw_name = raw(Path::new(name));
        c.db.execute(
            "INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state)
             VALUES(?1,?2,?2,?3,?3,'',1,1,?4,0,0,0,?5,'\"Complete\"')",
            params![parent.0, raw_name, name, dir, details],
        ).unwrap();
        RowId(c.db.last_insert_rowid())
    }

    fn fixture() -> (Catalog, RowId, RowId, RowId, ViewOptions) {
        let mut catalog = Catalog::open(Path::new(":memory:")).unwrap();
        let root = sort_metadata_tests::seed(&catalog, Path::new("C:/branch-projection-test"), &[]);
        let folder = insert(&catalog, root, "alpha", true, false);
        let neighbor = insert(&catalog, root, "beta", true, false);
        let anchor = insert(&catalog, neighbor, "keep.txt", false, false);
        for index in 0..MIN_ROWS {
            insert(&catalog, root, &format!("sibling-{index}.txt"), false, false);
        }
        catalog.db.execute("INSERT INTO expanded VALUES(1,?)", [neighbor.0]).unwrap();
        catalog.db.execute("INSERT INTO selection VALUES(1,?)", [anchor.0]).unwrap();
        let options = ViewOptions { show_hidden: false, ..ViewOptions::default() };
        catalog.project(1, &options, Some(anchor), 0).unwrap();
        (catalog, root, folder, anchor, options)
    }

    fn rows(c: &Catalog) -> Vec<(i64, i64, i64)> {
        c.db.prepare("SELECT seq,node,depth FROM visible WHERE panel=1 ORDER BY seq").unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap()
            .collect::<rusqlite::Result<Vec<_>>>().unwrap()
    }

    fn prepare(c: &Catalog, options: &ViewOptions, root: RowId, folder: RowId, how: Expansion) -> BranchProjection {
        c.prepare_branch_projection(1, root, folder, how, options, rows(c).len(), c.branch_stamp(options).unwrap()).unwrap()
    }

    fn apply(c: &mut Catalog, options: &ViewOptions, plan: BranchProjection) {
        let nodes = c.projection_reuse.node_revision();
        let tx = c.db.transaction().unwrap();
        assert!(plan.apply(&tx, 1, options, nodes).unwrap().is_some());
        tx.commit().unwrap();
    }

    #[test]
    fn first_read_and_fold_splice_match_full_projection_and_keep_anchor() {
        let (mut c, root, folder, anchor, options) = fixture();
        let mut open = prepare(&c, &options, root, folder, Expansion::One);
        c.enqueue_expansion(1, folder, Expansion::One).unwrap();
        assert!(open.accepts_scan(folder, 1, c.branch_stamp(&options)));
        insert(&c, folder, "child-10.txt", false, false);
        insert(&c, folder, "child-2.txt", false, false);
        insert(&c, folder, "hidden.txt", false, true);
        c.complete_expansion_work(1, folder, 1, true).unwrap();
        open.scan_committed(c.branch_stamp(&options).unwrap());
        apply(&mut c, &options, open);
        let opened = rows(&c);
        let summary = c.project(1, &options, Some(anchor), 0).unwrap();
        assert_eq!(rows(&c), opened);
        assert_eq!(opened.len(), MIN_ROWS + 5);
        assert_eq!(opened[summary.3].1, anchor.0);
        assert_eq!(summary.2, 1);

        let close = prepare(&c, &options, root, folder, Expansion::Collapse);
        c.enqueue_expansion(1, folder, Expansion::Collapse).unwrap();
        apply(&mut c, &options, close);
        let collapsed = rows(&c);
        let summary = c.project(1, &options, Some(anchor), 0).unwrap();
        assert_eq!(rows(&c), collapsed);
        assert_eq!(collapsed[summary.3].1, anchor.0);
        assert_eq!(summary.2, 1);
    }

    #[test]
    fn a_concurrent_sibling_change_rejects_the_splice() {
        let (mut c, root, folder, _, options) = fixture();
        let plan = prepare(&c, &options, root, folder, Expansion::One);
        c.enqueue_expansion(1, folder, Expansion::One).unwrap();
        let new_sibling = insert(&c, root, "new-root-file.txt", false, false);
        assert!(!plan.accepts_scan(folder, 1, c.branch_stamp(&options)));
        c.complete_expansion_work(1, folder, 1, true).unwrap();
        c.project_with_branch(1, &options, None, 0, None, Some(&plan)).unwrap();
        assert!(rows(&c).iter().any(|row| row.1 == new_sibling.0));
    }

    #[test]
    fn opening_one_branch_among_a_thousand_expanded_keeps_order_and_anchor() {
        let (mut c, root, folder, anchor, options) = fixture();
        for index in 0..1024 {
            let sibling = insert(&c, root, &format!("open-{index}"), true, false);
            insert(&c, sibling, "existing.txt", false, false);
            c.db.execute("INSERT INTO expanded VALUES(1,?)", [sibling.0]).unwrap();
        }
        insert(&c, folder, "child-10.txt", false, false);
        insert(&c, folder, "child-2.txt", false, false);
        let original = c.project(1, &options, Some(anchor), 0).unwrap();
        let open = prepare(&c, &options, root, folder, Expansion::One);
        c.enqueue_expansion(1, folder, Expansion::One).unwrap();
        c.complete_expansion_work(1, folder, 1, true).unwrap();
        apply(&mut c, &options, open);
        let opened = rows(&c);
        let summary = c.selection_summary(1, Some(anchor), 0, opened.len()).unwrap();
        assert_eq!(summary.2, original.2);
        assert_eq!(summary.3, original.3 + 2);
        c.project(1, &options, Some(anchor), 0).unwrap();
        assert_eq!(rows(&c), opened);

        let close = prepare(&c, &options, root, folder, Expansion::Collapse);
        c.enqueue_expansion(1, folder, Expansion::Collapse).unwrap();
        apply(&mut c, &options, close);
        let collapsed = rows(&c);
        let summary = c.project(1, &options, Some(anchor), 0).unwrap();
        assert_eq!(rows(&c), collapsed);
        assert_eq!(summary, original);
    }

    #[test]
    fn wide_nonoverlapping_rank_shift_matches_full_projection() {
        let (mut c, root, folder, anchor, options) = fixture();
        for index in 0..1024 {
            insert(&c, folder, &format!("child-{index}.txt"), false, false);
        }
        c.project(1, &options, Some(anchor), 0).unwrap();
        let before = rows(&c);
        let open = prepare(&c, &options, root, folder, Expansion::One);
        c.enqueue_expansion(1, folder, Expansion::One).unwrap();
        c.complete_expansion_work(1, folder, 1, true).unwrap();
        apply(&mut c, &options, open);
        let opened = rows(&c);
        c.project(1, &options, Some(anchor), 0).unwrap();
        assert_eq!(rows(&c), opened);

        let close = prepare(&c, &options, root, folder, Expansion::Collapse);
        c.enqueue_expansion(1, folder, Expansion::Collapse).unwrap();
        apply(&mut c, &options, close);
        assert_eq!(rows(&c), before);
    }

    #[test]
    fn modified_tree_splices_preserve_verified_order_and_yield_at_the_flat_boundary() {
        let (mut c, root, folder, anchor, _) = fixture();
        c.native_date_display = true;
        let neighbor: i64 = c.db.query_row("SELECT parent FROM node WHERE id=?", [anchor.0], |row| row.get(0)).unwrap();
        c.db.execute(
            "UPDATE node SET modified=999,details=?1 WHERE id=?2",
            params![r#"{"attributes":16,"verification":"DirectorySnapshot"}"#, neighbor],
        ).unwrap();
        let newer = insert(&c, folder, "z-newer.txt", false, false);
        insert(&c, folder, "a-older.txt", false, false);
        c.db.execute("UPDATE node SET modified=42 WHERE id=?", [newer.0]).unwrap();
        let options = ViewOptions { sort: SortKey::Modified, descending: true, ..ViewOptions::default() };
        c.project(1, &options, Some(anchor), 0).unwrap();
        assert_eq!(rows(&c)[0].1, folder.0);
        let open = prepare(&c, &options, root, folder, Expansion::One);
        c.enqueue_expansion(1, folder, Expansion::One).unwrap();
        c.complete_expansion_work(1, folder, 1, true).unwrap();
        apply(&mut c, &options, open);
        let opened = rows(&c);
        assert_eq!(opened[1].1, newer.0);
        c.project(1, &options, Some(anchor), 0).unwrap();
        assert_eq!(rows(&c), opened);

        c.db.execute("DELETE FROM expanded WHERE panel=1 AND node!=?", [root.0]).unwrap();
        let (_, total, _, _) = c.project(1, &options, None, 0).unwrap();
        assert_eq!(rows(&c)[0].1, neighbor);
        let stamp = c.branch_stamp(&options).unwrap();
        assert!(c.prepare_branch_projection(1, root, folder, Expansion::One, &options, total, stamp).is_none());
        c.enqueue_expansion(1, folder, Expansion::One).unwrap();
        c.complete_expansion_work(1, folder, 1, true).unwrap();
        let (_, total, _, _) = c.project(1, &options, None, 0).unwrap();
        assert_eq!(rows(&c)[0].1, folder.0);
        assert!(c.prepare_branch_projection(1, root, folder, Expansion::Collapse, &options, total, stamp).is_none());
    }

    #[test]
    fn interrupting_the_suffix_rewrite_rolls_back_all_visible_rows() {
        use std::sync::{Arc, atomic::AtomicU64};

        let (mut c, root, folder, anchor, options) = fixture();
        insert(&c, folder, "child.txt", false, false);
        c.project(1, &options, Some(anchor), 0).unwrap();
        let before = rows(&c);
        let plan = prepare(&c, &options, root, folder, Expansion::One);
        c.enqueue_expansion(1, folder, Expansion::One).unwrap();
        c.complete_expansion_work(1, folder, 1, true).unwrap();

        let cancel = Cancel::default();
        let token = cancel.clone();
        c.db.create_scalar_function("cancel_branch_rewrite", 0, rusqlite::functions::FunctionFlags::SQLITE_UTF8,
            move |_| { token.cancel(); Ok(0i64) }).unwrap();
        c.db.execute_batch("CREATE TEMP TRIGGER interrupt_branch AFTER UPDATE OF node ON visible
            BEGIN SELECT cancel_branch_rewrite(); END;").unwrap();
        let control = projection_control::Control {
            epoch: Arc::new(AtomicU64::new(0)), expected: 0, cancel: Some(cancel.clone()), page: None,
        };
        assert_eq!(c.project_with_branch(1, &options, Some(anchor), 0, Some(control), Some(&plan)).unwrap(), None);
        assert!(cancel.is_cancelled());
        assert_eq!(rows(&c), before);
        assert!(c.db.is_autocommit());
    }
}
