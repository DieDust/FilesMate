//! Rank siblings with the regular SQL comparator. Only the small set of
//! branching parents needs an explicit stack. A leaf directory can append
//! every file in one INSERT without constructing per-file ancestry strings.
use super::*;
use std::collections::{HashMap, HashSet};

const MAX_OPEN: usize = 4096;
const MAX_BRANCH_ROWS: usize = 32768;

enum Visit {
    Directory(i64, i64),
    Child(i64, i64),
}

pub(super) fn append(
    db: &Connection,
    panel: u64,
    root: RowId,
    options: &ViewOptions,
    patterns: &str,
    order: &str,
    guard: Option<&projection_control::Guard<'_>>,
) -> rusqlite::Result<Option<usize>> {
    let check = || match guard {
        Some(g) => g.checkpoint(),
        None => Ok(()),
    };
    let mut open = HashSet::new();
    let mut parents = HashSet::new();
    {
        let mut stmt = db.prepare(
            "SELECT n.id,n.parent FROM expanded e JOIN node n ON n.id=e.node
             WHERE e.panel=?1 AND n.id!=?2 AND n.dir=1 AND n.parent IS NOT NULL LIMIT ?3",
        )?;
        let mut rows = stmt.query(params![panel as i64, root.0, MAX_OPEN + 1])?;
        while let Some(row) = rows.next()? {
            open.insert(row.get::<_, i64>(0)?);
            parents.insert(row.get::<_, i64>(1)?);
        }
    }
    if open.len() > MAX_OPEN {
        return Ok(None);
    }

    let source = "FROM node WHERE parent=?1
        AND (?2 OR (coalesce(json_extract(details,'$.attributes'),0)&2)=0)
        AND (?3='' OR fm_matches_patterns(dir,key,?3))";
    // Bound the plan, never the results. The wide-tree fallback starts before
    // a single visible row is written, inside the same cancellable transaction.
    let mut branches = HashMap::new();
    let mut left = MAX_BRANCH_ROWS;
    let mut queue = vec![root.0];
    let mut rank = db.prepare(&format!("SELECT id {source} ORDER BY {order} LIMIT ?4"))?;
    while let Some(parent) = queue.pop() {
        check()?;
        if !parents.contains(&parent) {
            continue;
        }
        if branches.contains_key(&parent) {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let mut siblings = Vec::new();
        let mut rows = rank.query(params![parent, options.show_hidden, patterns, left + 1])?;
        while let Some(row) = rows.next()? {
            if left == 0 {
                return Ok(None);
            }
            let id: i64 = row.get(0)?;
            left -= 1;
            siblings.push(id);
            if open.contains(&id) {
                queue.push(id);
            }
        }
        branches.insert(parent, siblings);
    }
    let mut leaf = db.prepare(&format!(
        "INSERT INTO visible SELECT ?4,?5+row_number() OVER(ORDER BY {order})-1,id,?6 {source}"
    ))?;
    let mut item = db.prepare("INSERT INTO visible VALUES(?1,?2,?3,?4)")?;
    let mut count = 0usize;
    let mut pending = vec![Visit::Directory(root.0, 0)];
    while let Some(task) = pending.pop() {
        if count % 64 == 0 || matches!(&task, Visit::Directory(..)) {
            check()?;
        }
        match task {
            Visit::Directory(parent, depth) => {
                if let Some(siblings) = branches.remove(&parent) {
                    pending.extend(siblings.into_iter().rev().map(|id| Visit::Child(id, depth)));
                } else {
                    count += leaf.execute(params![
                        parent,
                        options.show_hidden,
                        patterns,
                        panel as i64,
                        count,
                        depth
                    ])?;
                }
            }
            Visit::Child(id, depth) => {
                count += item.execute(params![panel as i64, count, id, depth])?;
                if open.contains(&id) {
                    pending.push(Visit::Directory(id, depth + 1));
                }
            }
        }
    }
    Ok(Some(count))
}
