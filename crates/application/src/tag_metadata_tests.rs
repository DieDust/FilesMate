use super::*;
use fm_platform_windows::inspect;

fn fixture(label: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "fm-tags-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&p).unwrap();
    p
}
fn file(root: &Path, name: &str) -> LocatedFile {
    let p = root.join(name);
    fs::write(&p, b"owned tag fixture").unwrap();
    inspect(&p).unwrap().file
}
fn create(store: &mut Store, title: &str) -> Tag {
    store
        .create(
            title,
            0x00a981,
            store.revision().unwrap(),
            &Cancel::default(),
        )
        .unwrap()
        .value
}

#[test]
fn grouped_catalog_migrates_v1_and_bulk_mutations_preserve_files() {
    let root = fixture("types-v1");
    let mut store = Store::open(&root).unwrap();
    let legacy = create(&mut store, "Legacy label");
    let legacy_file = file(&root, "legacy.txt");
    let cancel = Cancel::default();
    store.assign(&[legacy_file.clone()], &[legacy.id], Assignment::Add, store.revision().unwrap(), &cancel).unwrap();
    let version = store.revision().unwrap();
    store.db.execute_batch("DROP TABLE tag_type_binding; DROP TABLE tag_type;").unwrap();
    drop(store);

    let mut store = Store::open_existing(&root).unwrap();
    let snapshot = store.snapshot().unwrap();
    assert_eq!(snapshot.revision, version);
    assert_eq!(snapshot.tags, [legacy.clone()]);
    assert_eq!(snapshot.tag_type(legacy.id), None);
    assert_eq!(store.find(legacy.id, None, 10).unwrap().files, [legacy_file.clone()]);
    store.save_type(None, "Travel", "plane", version, &cancel).unwrap();
    let snapshot = store.snapshot().unwrap();
    let travel = snapshot.types.iter().find(|item| item.name == "Travel").unwrap().id;
    let other = store.create_in_type("Itinerary", 0xd99932, Some(travel), snapshot.revision, &cancel).unwrap();
    let both = [legacy.id, other.value.id];
    let before = other.revision;
    assert!(store.move_tags(&[legacy.id, -3], Some(Some(travel)), Some(0xe95750), before, &cancel).is_err());
    assert!(store.move_tags(&[legacy.id, i64::MAX], Some(Some(travel)), Some(0xe95750), before, &cancel).is_err());
    assert_eq!(store.snapshot().unwrap().tag_type(legacy.id), None);
    assert_eq!(store.revision().unwrap(), before);
    let changed = store.move_tags(&both, Some(Some(travel)), Some(0xe95750), before, &cancel).unwrap();
    assert!(store.delete_tags(&both, before, &cancel).is_err());
    let order = [other.value.id, legacy.id];
    let sorted = store.reorder(&order, changed.revision, &cancel).unwrap();
    drop(store);

    let mut store = Store::open_existing(&root).unwrap();
    let snapshot = store.snapshot().unwrap();
    assert_eq!(snapshot.tags.iter().map(|tag| tag.id).collect::<Vec<_>>(), order);
    assert!(snapshot.tags.iter().all(|tag| tag.color == 0xe95750 && snapshot.tag_type(tag.id) == Some(travel)));
    assert_eq!(store.tags_for(legacy_file.id).unwrap()[0].id, legacy.id);
    store.delete_tags(&both, sorted.revision, &cancel).unwrap();
    assert!(store.tags_for(legacy_file.id).unwrap().is_empty());
    let deleted = store.snapshot().unwrap();
    assert!(deleted.type_by_tag.is_empty());
    let receipt = deleted.deletions.first().unwrap();
    assert_eq!(receipt.count, 2);
    assert!(!receipt.restored);
    let event = receipt.id;
    drop(store);

    let mut store = Store::open_existing(&root).unwrap();
    let duplicate = create(&mut store, "Itinerary");
    let conflict_revision = store.revision().unwrap();
    assert!(store.restore_deleted_tags(event, conflict_revision, &cancel).is_err());
    assert_eq!(store.revision().unwrap(), conflict_revision);
    assert_eq!(store.snapshot().unwrap().tags, [duplicate.clone()]);
    store.delete(duplicate.id, conflict_revision, &cancel).unwrap();
    store.restore_deleted_tags(event, store.revision().unwrap(), &cancel).unwrap();
    let restored = store.snapshot().unwrap();
    assert_eq!(restored.tags, snapshot.tags);
    assert_eq!(restored.type_by_tag, snapshot.type_by_tag);
    assert!(restored.deletions.iter().any(|record| record.id == event && record.restored));
    assert_eq!(store.find(legacy.id, None, 10).unwrap().files, [legacy_file.clone()]);
    assert_eq!(fs::read(&legacy_file.path).unwrap(), b"owned tag fixture");
}

#[test]
fn fixture_crud_order_assignment_removal_and_reopen_persist() {
    let root = fixture("crud");
    let captured = file(&root, "work.txt");
    let cancel = Cancel::default();
    let mut s = Store::open(&root).unwrap();
    let important = create(&mut s, "Important");
    let todo = create(&mut s, "Todo");
    let r = s.revision().unwrap();
    s.reorder(&[todo.id, important.id], r, &cancel).unwrap();
    assert_eq!(s.snapshot().unwrap().tags[0].id, todo.id);
    let r = s.revision().unwrap();
    assert!(s.create(" IMPORTANT ", 0, r, &cancel).is_err());
    assert_eq!(s.revision().unwrap(), r);
    s.update(important.id, "Priority", 0xffaa00, r, &cancel)
        .unwrap();
    s.assign(
        &[captured.clone()],
        &[important.id, todo.id],
        Assignment::Add,
        s.revision().unwrap(),
        &cancel,
    )
    .unwrap();
    let revision = s.revision().unwrap();
    drop(s);
    let mut s = Store::open(&root).unwrap();
    assert_eq!(s.revision().unwrap(), revision);
    let tags = s.tags_for(captured.id).unwrap();
    assert_eq!(tags.len(), 2);
    assert_eq!(tags[1].name, "Priority");
    assert_eq!(tags[1].color, 0xffaa00);
    s.assign(
        &[captured.clone()],
        &[todo.id],
        Assignment::Remove,
        s.revision().unwrap(),
        &cancel,
    )
    .unwrap();
    assert_eq!(s.tags_for(captured.id).unwrap().len(), 1);
    s.delete(important.id, s.revision().unwrap(), &cancel)
        .unwrap();
    assert!(s.tags_for(captured.id).unwrap().is_empty());
    assert!(s.find(todo.id, None, 10).unwrap().files.is_empty());
    assert_eq!(fs::read(&captured.path).unwrap(), b"owned tag fixture");
}

#[test]
fn fixture_same_volume_rename_retains_identity_and_replacement_never_inherits() {
    let root = fixture("rename");
    let old = file(&root, "original.txt");
    let mut s = Store::open(&root).unwrap();
    let t = create(&mut s, "Keep");
    let cancel = Cancel::default();
    s.assign(
        &[old.clone()],
        &[t.id],
        Assignment::Add,
        s.revision().unwrap(),
        &cancel,
    )
    .unwrap();
    let new_path = root.join("renamed.txt");
    fs::rename(&old.path, &new_path).unwrap();
    let renamed = inspect(&new_path).unwrap().file;
    assert_eq!(old.id, renamed.id);
    assert_eq!(s.tags_for(renamed.id).unwrap()[0].id, t.id);
    s.observe(&[renamed.clone()], s.revision().unwrap(), &cancel)
        .unwrap();
    assert_eq!(s.find(t.id, None, 10).unwrap().files, [renamed.clone()]);
    let replacement = file(&root, "original.txt");
    assert_ne!(replacement.id, old.id);
    assert!(s.tags_for(replacement.id).unwrap().is_empty());
    let revision = s.revision().unwrap();
    assert!(
        s.assign(&[old], &[t.id], Assignment::Add, revision, &cancel)
            .is_err()
    );
    assert_eq!(s.revision().unwrap(), revision);
    assert_eq!(s.find(t.id, None, 10).unwrap().files, [renamed]);
    assert!(s.tags_for(replacement.id).unwrap().is_empty());
}

#[test]
fn fixture_stale_cancelled_and_invalid_batches_are_atomic_across_connections() {
    let root = fixture("atomic");
    let first = file(&root, "first.txt");
    let second = file(&root, "second.txt");
    let mut a = Store::open(&root).unwrap();
    let mut b = Store::open(&root).unwrap();
    let cancel = Cancel::default();
    let stale = b.revision().unwrap();
    let t = create(&mut a, "New");
    assert!(
        b.assign(&[first.clone()], &[t.id], Assignment::Add, stale, &cancel)
            .unwrap_err()
            .contains("Stale")
    );
    let revision = a.revision().unwrap();
    assert!(
        a.assign(
            &[first.clone(), second.clone()],
            &[t.id, i64::MAX],
            Assignment::Replace,
            revision,
            &cancel
        )
        .is_err()
    );
    assert!(a.tags_for(first.id).unwrap().is_empty());
    assert!(a.tags_for(second.id).unwrap().is_empty());
    assert_eq!(a.revision().unwrap(), revision);
    let cancelled = Cancel::default();
    cancelled.cancel();
    assert!(a.create("No", 0, revision, &cancelled).is_err());
    // Cancellation after SQL has executed must roll back both data and revision.
    let during = Cancel::default();
    assert!(
        a.write(revision, &during, |tx| {
            tx.execute("DELETE FROM tag", []).map_err(error)?;
            during.cancel();
            Ok(((), true))
        })
        .is_err()
    );
    assert_eq!(a.snapshot().unwrap().tags[0].id, t.id);
    assert_eq!(b.revision().unwrap(), revision);
    assert!(a.reorder(&[i64::MAX], revision, &cancel).is_err());
    assert_eq!(a.snapshot().unwrap().tags[0].position, 0);
}

#[test]
fn fixture_keyset_pagination_noop_revision_and_replace_set() {
    let root = fixture("pages");
    let files = (0..5)
        .map(|n| file(&root, &format!("{n}.txt")))
        .collect::<Vec<_>>();
    let mut s = Store::open(&root).unwrap();
    let t = create(&mut s, "Page");
    let other = create(&mut s, "Other");
    let cancel = Cancel::default();
    s.assign(
        &files,
        &[t.id],
        Assignment::Add,
        s.revision().unwrap(),
        &cancel,
    )
    .unwrap();
    let revision = s.revision().unwrap();
    s.assign(&files, &[t.id], Assignment::Add, revision, &cancel)
        .unwrap();
    assert_eq!(s.revision().unwrap(), revision);
    let mut after = None;
    let mut ids = Vec::new();
    loop {
        let page = s.find(t.id, after, 2).unwrap();
        assert_eq!(page.revision, revision);
        ids.extend(page.files.iter().map(|f| f.id));
        if page.next.is_none() {
            break;
        }
        after = page.next;
    }
    assert_eq!(ids.len(), 5);
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 5);
    assert!(s.find(t.id, None, 0).is_err());
    assert!(s.find(t.id, None, PAGE_LIMIT + 1).is_err());
    s.assign(
        &[files[0].clone()],
        &[other.id],
        Assignment::Replace,
        revision,
        &cancel,
    )
    .unwrap();
    assert_eq!(s.tags_for(files[0].id).unwrap()[0].id, other.id);
    assert_eq!(s.find(t.id, None, 10).unwrap().files.len(), 4);
    s.assign(
        &[files[0].clone()],
        &[],
        Assignment::Replace,
        s.revision().unwrap(),
        &cancel,
    )
    .unwrap();
    assert!(s.tags_for(files[0].id).unwrap().is_empty());
}

#[test]
fn fixture_limits_and_full_unsigned_identity_keys() {
    let root = fixture("limits");
    let captured = file(&root, "bounded.txt");
    let mut s = Store::open(&root).unwrap();
    let cancel = Cancel::default();
    assert_ne!(
        key(FileId {
            volume: u64::MAX,
            object: u64::MAX
        }),
        key(FileId {
            volume: 0,
            object: 0
        })
    );
    assert!(s.create(" ", 0, 0, &cancel).is_err());
    assert!(s.create(&"x".repeat(65), 0, 0, &cancel).is_err());
    assert!(s.create("ok", 0x1000000, 0, &cancel).is_err());
    let mut ids = Vec::new();
    for i in 0..65 {
        ids.push(create(&mut s, &format!("Tag {i}")).id);
    }
    s.assign(
        &[captured.clone()],
        &ids[..64],
        Assignment::Add,
        s.revision().unwrap(),
        &cancel,
    )
    .unwrap();
    let revision = s.revision().unwrap();
    assert!(
        s.assign(
            &[captured.clone()],
            &ids[64..],
            Assignment::Add,
            revision,
            &cancel
        )
        .is_err()
    );
    assert_eq!(s.revision().unwrap(), revision);
    assert_eq!(s.tags_for(captured.id).unwrap().len(), 64);
    assert!(
        s.assign(
            &[captured.clone(), captured],
            &[],
            Assignment::Replace,
            revision,
            &cancel
        )
        .is_err()
    );
}

#[test]
fn fixture_unknown_schema_and_legacy_payload_are_preserved() {
    let root = fixture("foreign");
    let legacy = root.join("metadata.db");
    fs::write(&legacy, b"owned legacy sentinel").unwrap();
    let dir = root.join("metadata-v1");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("tags.sqlite3");
    {
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE foreign_payload(value TEXT); INSERT INTO foreign_payload VALUES('keep'); PRAGMA user_version=99;").unwrap();
    }
    let before = fs::read(&path).unwrap();
    assert!(Store::open(&root).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read(&legacy).unwrap(), b"owned legacy sentinel");
    assert!(!dir.join("tags.sqlite3-wal").exists());
    assert!(Store::open(Path::new("relative-root")).is_err());
}

#[test]
fn fixture_non_unicode_path_roundtrip_uses_existing_contract_encoding() {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let root = fixture("utf16");
    let odd = root.join(OsString::from_wide(&[
        0x74, 0x61, 0x67, 0xd800, 0x2e, 0x74, 0x78, 0x74,
    ]));
    fs::write(&odd, b"owned non-unicode name").unwrap();
    let captured = inspect(&odd).unwrap().file;
    let mut s = Store::open(&root).unwrap();
    let t = create(&mut s, "Unicode");
    s.assign(
        &[captured.clone()],
        &[t.id],
        Assignment::Add,
        s.revision().unwrap(),
        &Cancel::default(),
    )
    .unwrap();
    drop(s);
    let s = Store::open(&root).unwrap();
    assert_eq!(s.find(t.id, None, 1).unwrap().files, [captured]);
    assert_eq!(fs::read(odd).unwrap(), b"owned non-unicode name");
}

#[test]
fn catalog_reopens_after_storage_is_available_and_keeps_existing_labels() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path()).unwrap();
    let label = create(&mut store, "Existing label");
    let path = store.path().to_owned();
    drop(store);

    let denied = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
    let err = Store::open(root.path()).err().expect("tag database was locked");
    assert!(storage_access_failed(&err), "{err}");
    assert!(err.contains("SQLite"), "{err}");
    drop(denied);

    let recovered = Store::open(root.path()).unwrap();
    assert_eq!(recovered.snapshot().unwrap().tags, [label]);
}

#[test]
fn staged_tag_catalog_never_replaces_an_existing_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("tags.sqlite3");
    fs::write(&path, b"unrelated file").unwrap();
    initialize_catalog(root.path(), &path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"unrelated file");
}
