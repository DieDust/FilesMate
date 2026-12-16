//! Use the committed filename index, never the privileged scanner. All returned
//! paths must still pass live user-scope, ancestor and metadata checks.
use super::*;
use crate::native_search_runtime::contains;
use fm_index::native_filename_index::Snapshot as Names;

fn terms(f: &Filter) -> Vec<&str> {
    if let Some(literal) = f
        .query
        .split(['*', '?'])
        .filter(|s| !s.trim().is_empty())
        .max_by_key(|s| s.len())
    {
        return vec![literal];
    }
    if !f.any.is_empty() {
        return f.any.iter().map(String::as_str).collect();
    }
    Vec::new()
}

pub(super) fn visit(
    search: &mut Search<'_>,
    root: &Path,
    stores: &[PathBuf],
) -> Result<Option<u64>, String> {
    if stores.is_empty() {
        return Ok(None);
    }
    let terms = terms(&search.filter);
    // A query with no positive literal is better served by bulk directory
    // enumeration than by reconstructing and opening every indexed path.
    if terms.is_empty() {
        return Ok(None);
    }
    let mut candidates = Vec::new();
    for store in stores {
        let Ok(db) = Names::open(store) else { continue };
        if db.is_network_snapshot().ok() != Some(false) {
            continue;
        }
        let Ok(base) = db.source_root() else { continue };
        if contains(&base, root) && db.source_identity().is_ok() {
            candidates.push((base.components().count(), db));
        }
    }
    let Some((_, db)) = candidates.into_iter().max_by_key(|v| v.0) else {
        return Ok(None);
    };
    let Ok(revision) = db.revision() else {
        return Ok(None);
    };
    let mut paths = Vec::new();
    let cancel = &search.ctx.cancel;
    for (i, term) in terms.iter().enumerate() {
        let token = cancel.clone();
        let result = db.visit_filtered(
            term,
            |hit| {
                if cancel.is_cancelled() {
                    return false;
                }
                if !contains(root, &hit.path) {
                    return true;
                }
                let depth = hit
                    .path
                    .components()
                    .count()
                    .saturating_sub(root.components().count());
                if depth == 0 || depth - 1 > search.depth {
                    return true;
                }
                if i > 0 {
                    let lower = hit.name.to_string_lossy().to_lowercase();
                    if terms[..i].iter().any(|k| lower.contains(k)) {
                        return true;
                    }
                }
                if hit
                    .path
                    .components()
                    .any(|c| matches!(c, Component::ParentDir))
                {
                    return true;
                }
                // Reconstruct from the requested root to preserve the user's spelling
                // and avoid returning verbatim Win32 prefixes from the native index.
                let mut path = root.to_owned();
                for c in hit.path.components().skip(root.components().count()) {
                    if !matches!(c, Component::Normal(_)) {
                        return true;
                    }
                    path.push(c);
                }
                paths.push(path);
                true
            },
            move || token.is_cancelled(),
        );
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        // A new committed revision between OR terms cannot safely be unioned.
        if result.ok() != Some(revision) {
            return Ok(None);
        }
    }
    drop(db);
    let mut checked = HashMap::<PathBuf, Option<bool>>::new();
    for path in paths {
        if search.ctx.cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        search.scanned += 1;
        let Some(dir) = path.parent() else { continue };
        let admitted = *checked.entry(dir.to_path_buf()).or_insert_with(|| {
            for d in dir.ancestors().take_while(|d| *d != root) {
                let attrs = fs::symlink_metadata(d).ok()?.file_attributes();
                if attrs & 0x400 != 0 {
                    return None;
                }
                if !search.hidden && attrs & 2 != 0 {
                    return Some(false);
                }
            }
            Some(true)
        });
        if admitted != Some(true) {
            if admitted.is_none() {
                search.skip("unverified_paths");
            }
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            search.skip("stale_or_inaccessible");
            continue;
        };
        if !search.hidden && meta.file_attributes() & 2 != 0 {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            search.skip("invalid_names");
            continue;
        };
        search.candidate(dir, name, &meta);
    }
    Ok(Some(revision))
}
