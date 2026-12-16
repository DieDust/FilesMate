//! A read-only snapshot for one search, shared by all native sources and merge passes.
use super::{Store, Result, error, FILE_LIMIT, FILE_TAG_LIMIT, TAG_LIMIT};
use fm_contracts::{Cancel, FileId};
use std::{collections::HashMap, path::Path};

type Keys = HashMap<FileId, Vec<u16>>;

fn identity(key: &str) -> Result<FileId> {
    let invalid = || "Invalid tag assignment identity".to_string();
    let (v, o) = key.split_once(':').ok_or_else(invalid)?;
    if v.len() != 16 || o.len() != 16 { return Err(invalid()); }
    Ok(FileId {
        volume: u64::from_str_radix(v, 16).map_err(|_| invalid())?,
        object: u64::from_str_radix(o, 16).map_err(|_| invalid())?,
    })
}

pub(crate) fn search_tag_keys(root: &Path, cancel: &Cancel) -> Result<Keys> {
    if cancel.is_cancelled() { return Err("Search cancelled".into()); }
    let Some(mut store) = Store::open_read_only(root)? else { return Ok(Keys::new()); };
    let tx = store.db.transaction().map_err(error)?;
    // Order tag names once. Assigned tags within a file retain catalog order,
    // exactly as in the folder view's FM_TAGS collation.
    let mut tags = Vec::new();
    let mut names = tx.prepare("SELECT id,name FROM tag ORDER BY position,id").map_err(error)?;
    let mut cursor = names.query([]).map_err(error)?;
    while let Some(row) = cursor.next().map_err(error)? {
        if tags.len() >= TAG_LIMIT { return Err("Tag count limit".into()); }
        tags.push((row.get::<_, i64>(0).map_err(error)?, row.get::<_, String>(1).map_err(error)?));
    }
    let mut indices: Vec<_> = (0..tags.len()).collect();
    let cmp = |i: usize, j: usize| fm_directory::catalog::natural(&tags[i].1, &tags[j].1);
    indices.sort_by(|&a, &b| cmp(a, b));
    let mut ranks = vec![0u16; tags.len()];
    for pair in indices.windows(2) {
        ranks[pair[1]] = ranks[pair[0]] + u16::from(!cmp(pair[0], pair[1]).is_eq());
    }
    let positions: HashMap<_, _> = tags.iter().enumerate().map(|(i,t)| (t.0, i as u16)).collect();
    let mut keys = Keys::new();
    let mut stmt = tx.prepare("SELECT file_key,tag_id FROM assignment").map_err(error)?;
    let mut rows = stmt.query([]).map_err(error)?;
    while let Some(row) = rows.next().map_err(error)? {
        if cancel.is_cancelled() { return Err("Search cancelled".into()); }
        let file = identity(row.get_ref(0).map_err(error)?.as_str().map_err(error)?)?;
        let id = row.get::<_, i64>(1).map_err(error)?;
        let ids = keys.entry(file).or_default();
        if ids.len() >= FILE_TAG_LIMIT { return Err("File tag limit".into()); }
        ids.push(*positions.get(&id).ok_or("Unknown assigned tag")?);
        if keys.len() > FILE_LIMIT as usize { return Err("Tagged file count limit".into()); }
    }
    for ids in keys.values_mut() {
        ids.sort_unstable();
        for pos in ids { *pos = ranks[*pos as usize]; }
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tag_metadata::Assignment;
    use fm_contracts::{Entry, SearchSnapshot, ViewOptions};
    use fm_query::conditions::SearchQuery;

    #[test]
    fn native_tag_keys_preserve_file_identity_natural_order_and_secondary_sort() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = Cancel::default();
        assert!(search_tag_keys(dir.path(), &cancel).unwrap().is_empty());
        assert!(!dir.path().join("metadata-v1").exists());
        let mut store = Store::open(dir.path()).unwrap();
        let mut entries: Vec<Entry> = ["a", "b", "c", "d"].into_iter().map(|name| {
            let path = dir.path().join(name);
            std::fs::write(&path, b"test").unwrap();
            Entry {
                file: fm_platform_windows::locate(&path).unwrap(),
                name: name.to_owned(), is_dir: false, is_link: false, size: 4, modified_ms: 0,
                details: Default::default(),
            }
        }).collect();
        let ten = store.create("序号10", 255, store.revision().unwrap(), &cancel).unwrap().value.id;
        let two = store.create("序号2", 255, store.revision().unwrap(), &cancel).unwrap().value.id;
        for (i, ids) in [(0, vec![two, ten]), (1, vec![ten]), (2, vec![two])] {
            store.assign(&[entries[i].file.clone()], &ids, Assignment::Replace,
                         store.revision().unwrap(), &cancel).unwrap();
        }
        let before = store.revision().unwrap();
        let keys = search_tag_keys(dir.path(), &cancel).unwrap();
        assert_eq!(before, store.revision().unwrap());
        assert_eq!(keys.len(), 3);
        let order = |primary: &str, secondary: Option<&str>, reverse: bool| {
            let mut search = SearchSnapshot::default();
            search.sort = primary.to_owned();
            search.descending = reverse;
            search.ranking.smart_enabled = false;
            search.ranking.secondary_sort = secondary.map(str::to_owned);
            search.ranking.secondary_descending = reverse;
            let options = ViewOptions { search: Some(search), ..Default::default() };
            let query = SearchQuery::default();
            assert!(fm_index::native_entry_order(&options, &query).is_err());
            fm_index::native_entry_order_with_tags(&options, &query, Some(keys.clone())).unwrap()
        };
        for (primary, secondary, descending, expected) in [
            ("tags", None, false, "dcba"), ("tags", None, true, "abcd"),
            ("size", Some("tags"), false, "dcba"), ("size", Some("tags"), true, "abcd"),
        ] {
            let order = order(primary, secondary, descending);
            order.sort_for_storage(&mut entries);
            assert_eq!(entries.iter().map(|entry|entry.name.as_str()).collect::<String>(), expected);
        }
        cancel.cancel();
        assert!(search_tag_keys(dir.path(), &cancel).is_err());
    }
}
