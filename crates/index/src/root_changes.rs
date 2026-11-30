//! A group receipt maps original roots once; remove all old keys before registering new keys.
use super::*;

pub(super) fn apply(
    store: &Store,
    roots: &mut HashMap<PathBuf, Root>,
    changes: &[(LocatedFile, Option<LocatedFile>)],
) -> Result<bool, String> {
    let fence = roots
        .values()
        .map(|r| r.epoch)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let mut moved = Vec::new();
    let mut failed = Vec::new();
    for (old, root) in roots.iter() {
        let exact = changes.iter().find(|(source, _)| source.id == root.file.id);
        let ancestor = changes
            .iter()
            .filter_map(|(source, destination)| {
                old.strip_prefix(&source.path).ok().map(|suffix| {
                    (
                        source.path.components().count(),
                        destination,
                        suffix.to_path_buf(),
                    )
                })
            })
            .max_by_key(|(depth, _, _)| *depth);
        let candidate = if let Some((_, destination)) = exact {
            Some(destination.clone())
        } else {
            ancestor.map(|(_, destination, suffix)| {
                destination.as_ref().map(|d| LocatedFile {
                    id: root.file.id,
                    path: d.path.join(suffix),
                })
            })
        };
        let Some(candidate) = candidate else {
            continue;
        };
        let Some(bound) = candidate else {
            failed.push((
                old.clone(),
                "捕获的位置回执确认根已移除；未读取替换对象".to_string(),
            ));
            continue;
        };
        let _scope_lease=store.read_scope.authorize(&bound.path)?;
        let _read = file_reads().enter(&bound.path, false, &Cancel::default())?;
        if let Err(e) = _scope_lease.verify(&bound) {
            failed.push((
                old.clone(),
                format!("捕获的目标根或子根身份不可用；未读取替换对象：{e}"),
            ));
        } else {
            moved.push((old.clone(), bound));
        }
    }
    if moved.is_empty() && failed.is_empty() {
        return Ok(false);
    }
    // No new root can displace another original root before its own receipt is applied.
    // Metadata removal is atomic; no physical file operation is available in this module.
    let tx = store.db.unchecked_transaction().map_err(error)?;
    // Free all old location keys together while preserving stable entry row IDs.
    // Otherwise the first scan in a name exchange would delete the other selected
    // identity at its new path. Private NUL-prefixed keys are never filesystem paths.
    let staged = moved
        .iter()
        .enumerate()
        .map(|(i, (old, bound))| {
            let mut marker = b"\0FM14-ROOT\0".to_vec();
            marker.extend_from_slice(&fence.to_le_bytes());
            marker.extend_from_slice(&(i as u64).to_le_bytes());
            (old, bound, marker)
        })
        .collect::<Vec<_>>();
    for (old, _, marker) in &staged {
        range_mutation::apply(&tx,range_mutation::Selection::Root(raw(old)),range_mutation::Change::StageRoot(marker.clone())).map_err(error)?;
    }
    for (_, bound, marker) in &staged {
        range_mutation::apply(&tx,range_mutation::Selection::Root(marker.clone()),range_mutation::Change::Root(raw(&bound.path)))
        .map_err(error)?;
    }
    for (old, _) in &moved {
        build_intent::remove(&tx, old)?;
        tx.execute("DELETE FROM roots WHERE path=?", [raw(old)])
            .map_err(error)?;
        range_mutation::apply(&tx,range_mutation::Selection::Root(raw(old)),range_mutation::Change::Refresh(-1))
            .map_err(error)?;
    }
    for (old, reason) in &failed {
        tx.execute(
            "UPDATE roots SET epoch=?,state=? WHERE path=?",
            params![fence, reason, raw(old)],
        )
        .map_err(error)?;
    }
    for old in moved
        .iter()
        .map(|(p, _)| p)
        .chain(failed.iter().map(|(p, _)| p))
    {
        tx.execute("DELETE FROM cursor_checkpoint WHERE root=?", [raw(old)])
            .map_err(error)?;
        tx.execute("DELETE FROM volume_cursor WHERE root=?", [raw(old)])
            .map_err(error)?;
    }
    // Transfer user intent in the same transaction, after freeing every old key.
    for (old, bound) in &moved {
        let paused = roots[old].build_paused;
        build_intent::set(&tx, &bound.path, paused)?;
        // Persist the destination identity before commit, even if re-verification below fails.
        tx.execute("INSERT OR REPLACE INTO roots VALUES(?,?,?,?)", params![
            raw(&bound.path), serde_json::to_string(bound).map_err(error)?, fence,
            if paused { "Cancelled" } else { "pending" }
        ]).map_err(error)?;
    }
    tx.commit().map_err(error)?;
    for (old, _) in &moved {
        if let Some(root) = roots.remove(old) {
            root.scan_cancel.cancel();
        }
    }
    for (old, reason) in failed {
        if let Some(root) = roots.get_mut(&old) {
            root.scan_cancel.cancel();
            root.awaiting_receipt = false;
            root.queued = false;
            root.epoch = fence;
            root.recovery = None;
            root.cursor = None;
            root.journal = None;
            root.state = LoadState::Failed(reason);
        }
    }
    for (_, bound) in moved {
        let path = bound.path;
        register(store, roots, path.clone())?;
        if let Some(root) = roots.get_mut(&path) {
            // Reject a late pre-transfer scan even when keys exchange within one millisecond.
            root.epoch = root.epoch.max(fence);
            root.recovery = None;
            root.cursor = None;
            root.journal = None;
            root.awaiting_receipt = false;
            root.queued = !root.build_paused;
            store
                .db
                .execute(
                    "UPDATE roots SET epoch=? WHERE path=?",
                    params![root.epoch, raw(&path)],
                )
                .map_err(error)?;
        }
    }
    Ok(true)
}
