use fm_contracts::{DirectoryRow, TreeLines};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};

/// Annotate a page of the accepted depth-first projection without enumerating
/// directories or persisting any paint data. Most rows only use the nearby depths.
pub(super) fn annotate(
    db: &Connection,
    panel: i64,
    start: usize,
    rows: &mut [DirectoryRow],
    next_depth: Option<u32>,
) -> rusqlite::Result<()> {
    let Some(first) = rows.first() else { return Ok(()); };
    if next_depth.unwrap_or(0) == 0 && rows.iter().all(|row| row.depth == 0) {
        return Ok(());
    }

    let mut projection = Projection { db, panel, end: None };
    let mut inherited = 0u128;
    if first.depth > 1 {
        for (seq, depth, path) in projection.visible_ancestors(first)? {
            let after = rows.iter().map(|row| row.depth).chain(next_depth).find(|d| *d <= depth);
            if projection.has_sibling(after, next_depth.is_some(), seq, depth, &path)? {
                inherited |= 1 << (depth - 1);
            }
        }
    }

    let mut nearest = next_depth.into_iter().collect::<Vec<_>>();
    let mut siblings = vec![false; rows.len()];
    for (i, row) in rows.iter().enumerate().rev() {
        while nearest.last().is_some_and(|depth| *depth > row.depth) {
            nearest.pop();
        }
        if (1..=TreeLines::MAX_DEPTH).contains(&row.depth) {
            siblings[i] = projection.has_sibling(nearest.last().copied(), next_depth.is_some(),
                (start + i) as i64, row.depth, &row.entry.file.path)?;
        }
        nearest.push(row.depth);
    }

    for (i, has_sibling) in siblings.into_iter().enumerate() {
        let depth = rows[i].depth;
        let parent = depth.saturating_sub(1).min(TreeLines::MAX_DEPTH);
        inherited &= u128::MAX.checked_shr(TreeLines::MAX_DEPTH - parent).unwrap_or(0);
        if has_sibling {
            inherited |= 1 << parent;
        }
        let children = rows.get(i + 1).map(|row| row.depth).or(next_depth).is_some_and(|d| d > depth);
        if depth != 0 || children {
            rows[i].tree_lines = Some(TreeLines::new(inherited, children));
        }
    }
    Ok(())
}

struct Projection<'a> {
    db: &'a Connection,
    panel: i64,
    end: Option<i64>,
}

impl Projection<'_> {
    fn visible_ancestors(&self, row: &DirectoryRow) -> rusqlite::Result<Vec<(i64, u32, PathBuf)>> {
        let mut query = self.db.prepare(
            "WITH RECURSIVE lineage(id) AS (
                SELECT parent FROM node WHERE id=?2
                UNION ALL SELECT n.parent FROM lineage a JOIN node n ON n.id=a.id
             ) SELECT v.seq,v.depth,n.path FROM lineage a
             CROSS JOIN visible v ON v.panel=?1 AND v.node=a.id
             JOIN node n ON n.id=a.id WHERE v.depth BETWEEN 1 AND ?3"
        )?;
        query.query_map(params![self.panel, row.id.0, TreeLines::MAX_DEPTH], |r| {
            Ok((r.get(0)?, r.get(1)?, super::path(r.get(2)?)))
        })?.collect()
    }

    fn has_sibling(&mut self, after: Option<u32>, page_continues: bool, seq: i64, depth: u32, folder: &Path)
        -> rusqlite::Result<bool>
    {
        if let Some(after) = after { return Ok(after == depth); }
        if !page_continues { return Ok(false); }

        // Only open subtrees crossing a page boundary reach this path. Descendants
        // are contiguous, so index seeks find their end without reading the subtree.
        let end = match self.end {
            Some(end) => end,
            None => {
                let end = self.db.query_row(
                    "SELECT coalesce(max(seq),-1)+1 FROM visible WHERE panel=?", [self.panel], |r| r.get(0))?;
                self.end = Some(end);
                end
            }
        };
        let mut seek = self.db.prepare(
            "SELECT v.depth,n.path FROM visible v JOIN node n ON n.id=v.node
             WHERE v.panel=?1 AND v.seq>=?2 ORDER BY v.seq LIMIT 1"
        )?;
        let mut low = seq + 1;
        let mut high = end;
        while low < high {
            let mid = low + (high - low) / 2;
            let entry = seek.query_row(params![self.panel, mid], |r| {
                Ok((r.get::<_, u32>(0)?, super::path(r.get(1)?)))
            }).optional()?;
            if entry.is_some_and(|(d, path)| d > depth && path.starts_with(folder)) {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        Ok(seek.query_row(params![self.panel, low], |r| r.get::<_, u32>(0)).optional()? == Some(depth))
    }
}
