use filesmate_compact_index_slice::*;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
static SERIAL: AtomicUsize = AtomicUsize::new(0);
fn fixture_path(label: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "fm-compact-{label}-{}-{}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir(&d).unwrap();
    d.join("synthetic.sqlite")
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}
fn meta(dir: bool) -> Metadata {
    Metadata {
        is_dir: dir,
        is_link: false,
        size: 123,
        modified: u64::MAX,
        created: Some(u64::MAX - 1),
        accessed: None,
        attributes: Some(if dir { 16 } else { 32 }),
    }
}
fn root() -> Root {
    Root {
        id: 1,
        root_location: 1,
        anchor: wide("C:\\fixture"),
        volume: u64::MAX,
        file_id: 1u128.to_le_bytes(),
        epoch: 7,
        journal: u64::MAX,
        next_usn: 100,
        metadata: meta(true),
        verification: Verification::DirectorySnapshot,
    }
}
fn ent(id: i64, parent: i64, name: &str, dir: bool) -> EntryInput {
    EntryInput {
        location: id,
        parent,
        name: wide(name),
        display_name: name.into(),
        file_id: (id as u128).to_le_bytes(),
        metadata: meta(dir),
        verification: Verification::HandleVerified,
    }
}
fn initial() -> (Store, Token) {
    let mut s = Store::memory().unwrap();
    let t = s.create_root(root()).unwrap();
    (s, t)
}
fn apply(s: &mut Store, t: &Token, cs: Vec<Change>) -> Token {
    s.apply(t, t.next_usn + 8192, &cs).unwrap()
}

#[test]
fn exact_metadata_native_names_and_location_verification() {
    let (mut s, t) = initial();
    let mut a = ent(2, 1, "lossy-label", false);
    a.name = vec![0xD800, 0x65, 0xDC00];
    a.metadata.size = u64::MAX;
    a.metadata.created = None;
    a.metadata.accessed = Some(0);
    a.metadata.attributes = None;
    a.verification = Verification::Failed("access denied".into());
    let t = apply(&mut s, &t, vec![Change::Put(a.clone())]);
    let got = s.get(&t, 2).unwrap();
    assert_eq!(got.name, a.name);
    assert_eq!(got.display_name, "lossy-label");
    assert_eq!(got.metadata, a.metadata);
    assert_eq!(got.verification, a.verification);
    assert_eq!(got.volume, u64::MAX);
    assert_eq!(got.file_id, a.file_id);
    let mut path = wide("C:\\fixture\\");
    path.extend(&a.name);
    assert_eq!(got.path, path);
    s.check().unwrap();
}
#[test]
fn hardlinks_share_metadata_but_not_verification_and_unlink_survives() {
    let (mut s, t) = initial();
    let a = ent(2, 1, "a", false);
    let mut b = ent(3, 1, "b", false);
    b.file_id = a.file_id;
    b.verification = Verification::Failed("denied at b".into());
    let t = apply(
        &mut s,
        &t,
        vec![Change::Put(a.clone()), Change::Put(b.clone())],
    );
    assert_eq!(s.counts(1).unwrap(), (2, 3));
    let mut m = a.metadata;
    m.size = 999;
    let t = apply(
        &mut s,
        &t,
        vec![Change::Metadata {
            file_id: a.file_id,
            metadata: m.clone(),
        }],
    );
    assert_eq!(s.get(&t, 2).unwrap().metadata, m);
    assert_eq!(s.get(&t, 3).unwrap().metadata, m);
    assert_ne!(
        s.get(&t, 2).unwrap().verification,
        s.get(&t, 3).unwrap().verification
    );
    let t = apply(&mut s, &t, vec![Change::Remove { location: 2 }]);
    assert_eq!(s.counts(1).unwrap(), (2, 2));
    assert_eq!(s.get(&t, 3).unwrap().display_name, "b");
    apply(&mut s, &t, vec![Change::Remove { location: 3 }]);
    assert_eq!(s.counts(1).unwrap(), (1, 1));
    s.check().unwrap();
}
#[test]
fn directory_move_preserves_children_reprojects_path_and_invalidates_page() {
    let (mut s, t) = initial();
    let t = apply(
        &mut s,
        &t,
        vec![
            Change::Put(ent(2, 1, "a", true)),
            Change::Put(ent(3, 1, "b", true)),
            Change::Put(ent(4, 2, "child", false)),
        ],
    );
    let old = s.get(&t, 4).unwrap();
    let writes = s.changed_rows_since_open();
    let next = apply(
        &mut s,
        &t,
        vec![Change::Move {
            location: 2,
            parent: 3,
            name: wide("renamed"),
            display_name: "renamed".into(),
        }],
    );
    assert_eq!(
        s.changed_rows_since_open() - writes,
        2,
        "one location plus checkpoint, no descendant rewrites"
    );
    let now = s.get(&next, 4).unwrap();
    assert_eq!(now.parent, old.parent);
    assert_eq!(now.file_id, old.file_id);
    assert_eq!(now.path, wide("C:\\fixture\\b\\renamed\\child"));
    assert!(matches!(s.get(&t, 4), Err(Error::Conflict)));
    assert!(matches!(
        s.page(&t, Scope::All, 0, 50, 100, true, |_, _| true),
        Err(Error::Conflict)
    ));
    s.check().unwrap();
}
#[test]
fn subtree_delete_keeps_external_hardlink_and_removes_orphans() {
    let (mut s, t) = initial();
    let a = ent(3, 2, "inside", false);
    let mut b = ent(4, 1, "outside", false);
    b.file_id = a.file_id;
    let t = apply(
        &mut s,
        &t,
        vec![
            Change::Put(ent(2, 1, "parent", true)),
            Change::Put(a),
            Change::Put(b),
        ],
    );
    let t = apply(&mut s, &t, vec![Change::Remove { location: 2 }]);
    assert_eq!(s.counts(1).unwrap(), (2, 2));
    assert_eq!(s.get(&t, 4).unwrap().path, wide("C:\\fixture\\outside"));
    assert!(matches!(s.get(&t, 3), Err(Error::NotFound)));
    s.check().unwrap();
}
#[test]
fn rejected_batch_rolls_back_data_and_checkpoint_and_replay_is_safe() {
    let (mut s, t) = initial();
    let t = apply(
        &mut s,
        &t,
        vec![
            Change::Put(ent(2, 1, "dir", true)),
            Change::Put(ent(3, 2, "sub", true)),
        ],
    );
    let before = s.get(&t, 2).unwrap();
    let mut m = meta(true);
    m.size = 888;
    let failed = s.apply(
        &t,
        99999,
        &[
            Change::Metadata {
                file_id: 2u128.to_le_bytes(),
                metadata: m,
            },
            Change::Move {
                location: 2,
                parent: 3,
                name: wide("cycle"),
                display_name: "cycle".into(),
            },
        ],
    );
    assert!(failed.is_err());
    assert_eq!(s.token(1).unwrap(), t);
    assert_eq!(s.get(&t, 2).unwrap(), before);
    let next = apply(&mut s, &t, vec![Change::Put(ent(4, 1, "file", false))]);
    assert!(matches!(
        s.apply(&t, next.next_usn, &[Change::Put(ent(4, 1, "file", false))]),
        Err(Error::Conflict)
    ));
    assert_eq!(s.counts(1).unwrap(), (4, 4));
    assert_eq!(s.token(1).unwrap(), next);
    s.check().unwrap();
}
#[test]
fn arbitrary_journal_offsets_allowed_but_wrong_journal_epoch_revision_rejected() {
    let (mut s, t) = initial();
    let n = s.apply(&t, 101_968, &[]).unwrap();
    assert_eq!(n.next_usn, 101_968);
    let mut bad = n.clone();
    bad.journal = 0;
    assert!(matches!(s.apply(&bad, 200000, &[]), Err(Error::Conflict)));
    let mut bad = n.clone();
    bad.epoch += 1;
    assert!(matches!(s.apply(&bad, 200000, &[]), Err(Error::Conflict)));
    let mut bad = n.clone();
    bad.revision += 1;
    assert!(matches!(s.apply(&bad, 200000, &[]), Err(Error::Conflict)));
    assert!(s.apply(&n, 1, &[]).is_err());
    assert_eq!(s.token(1).unwrap(), n);
}
#[test]
fn invalid_names_aliases_cross_root_parents_and_identity_replacement_rejected() {
    let (mut s, t) = initial();
    let t = apply(
        &mut s,
        &t,
        vec![
            Change::Put(ent(2, 1, "dir", true)),
            Change::Put(ent(3, 1, "f", false)),
        ],
    );
    for name in [
        vec![],
        wide("."),
        wide(".."),
        wide("a\\b"),
        wide("a/b"),
        vec![0],
    ] {
        let mut e = ent(4, 1, "bad", false);
        e.name = name;
        assert!(s.apply(&t, 200000, &[Change::Put(e)]).is_err());
        assert_eq!(s.token(1).unwrap(), t);
    }
    let mut alias = ent(4, 1, "alias", true);
    alias.file_id = 2u128.to_le_bytes();
    assert!(s.apply(&t, 200000, &[Change::Put(alias)]).is_err());
    let mut replacement = ent(3, 1, "replacement", false);
    replacement.file_id = 88u128.to_le_bytes();
    assert!(s.apply(&t, 200000, &[Change::Put(replacement)]).is_err());
    let mut r = root();
    r.id = 2;
    r.root_location = 100;
    r.volume = 99;
    r.anchor = wide("D:\\other");
    let rt = s.create_root(r).unwrap();
    assert!(
        s.apply(&t, 200000, &[Change::Put(ent(4, 100, "cross", false))])
            .is_err()
    );
    assert!(
        s.apply(&rt, 200000, &[Change::Put(ent(3, 100, "occupied", false))])
            .is_err()
    );
    assert_eq!(s.counts(2).unwrap(), (1, 1));
    let rt = apply(
        &mut s,
        &rt,
        vec![Change::Put(ent(101, 100, "local", false))],
    );
    assert_eq!(s.get(&rt, 101).unwrap().volume, 99);
    assert_eq!(s.token(1).unwrap(), t);
    s.check().unwrap();
}
#[test]
fn reparse_nodes_can_be_listed_but_not_used_as_traversal_parents() {
    let (mut s, t) = initial();
    let mut link = ent(2, 1, "junction", true);
    link.metadata.attributes = Some(0x410);
    link.metadata.is_link = true;
    let t = apply(&mut s, &t, vec![Change::Put(link)]);
    assert!(s.get(&t, 2).unwrap().metadata.is_link);
    assert!(
        s.apply(&t, 99999, &[Change::Put(ent(3, 2, "escape", false))])
            .is_err()
    );
    assert!(
        s.page(&t, Scope::Subtree(2), 0, 50, 100, true, |_, _| true)
            .is_err()
    );
    assert_eq!(s.token(1).unwrap(), t);
}
#[test]
fn bounded_pages_return_full_unicode_names_and_complete_paths_without_gaps() {
    let (mut s, t) = initial();
    let t = apply(
        &mut s,
        &t,
        (2..502)
            .map(|id| Change::Put(ent(id, 1, &format!("文件-{id}-ß-İ-K"), false)))
            .collect(),
    );
    let mut after = 0;
    let mut ids = Vec::new();
    let mut batches = 0;
    loop {
        let p = s
            .page(&t, Scope::All, after, 7, 13, true, |name, _| {
                name.contains("文件") && !name.contains("00")
            })
            .unwrap();
        assert!(p.scanned <= 13);
        assert!(p.entries.len() <= 7);
        for e in p.entries {
            assert_eq!(e.path, wide(&format!("C:\\fixture\\{}", e.display_name)));
            ids.push(e.location)
        }
        after = p.after_id;
        batches += 1;
        if p.done {
            break;
        }
        assert!(batches < 100);
    }
    let expect: Vec<_> = (2..502)
        .filter(|id| !format!("文件-{id}-ß-İ-K").contains("00"))
        .collect();
    assert_eq!(ids, expect);
    assert!(
        s.page(&t, Scope::All, 0, 257, 1, true, |_, _| true)
            .is_err()
    );
    assert!(
        s.page(&t, Scope::All, 0, 1, 8193, true, |_, _| true)
            .is_err()
    );
}
#[test]
fn hidden_ancestors_scope_and_move_invalidate_visibility() {
    let (mut s, t) = initial();
    let mut hidden = ent(2, 1, "hidden", true);
    hidden.metadata.attributes = Some(18);
    let t = apply(
        &mut s,
        &t,
        vec![
            Change::Put(hidden),
            Change::Put(ent(3, 2, "child", false)),
            Change::Put(ent(4, 1, ".dot-is-visible", false)),
            Change::Put(ent(5, 1, "visible", true)),
        ],
    );
    let page = s
        .page(&t, Scope::All, 0, 50, 100, false, |_, _| true)
        .unwrap();
    assert_eq!(
        page.entries.iter().map(|e| e.location).collect::<Vec<_>>(),
        [4, 5]
    );
    assert_eq!(
        s.page(&t, Scope::Subtree(2), 0, 50, 100, true, |_, _| true)
            .unwrap()
            .entries
            .iter()
            .map(|e| e.location)
            .collect::<Vec<_>>(),
        [3]
    );
    assert_eq!(
        s.page(&t, Scope::Children(1), 0, 50, 100, true, |_, _| true)
            .unwrap()
            .entries
            .iter()
            .map(|e| e.location)
            .collect::<Vec<_>>(),
        [2, 4, 5]
    );
    let t = apply(
        &mut s,
        &t,
        vec![Change::Move {
            location: 3,
            parent: 5,
            name: wide("child"),
            display_name: "child".into(),
        }],
    );
    assert!(!s.get(&t, 3).unwrap().ancestor_hidden);
    assert_eq!(
        s.page(&t, Scope::All, 0, 50, 100, false, |name, _| name == "child")
            .unwrap()
            .entries
            .len(),
        1
    );
}
#[test]
fn persistence_reopen_creation_collision_and_foreign_store_preservation() {
    let path = fixture_path("persist");
    let mut s = Store::create(&path).unwrap();
    let t = s.create_root(root()).unwrap();
    let t = apply(&mut s, &t, vec![Change::Put(ent(2, 1, "persisted", false))]);
    s.checkpoint().unwrap();
    drop(s);
    let bytes = std::fs::read(&path).unwrap();
    assert!(Store::create(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let mut s = Store::open(&path).unwrap();
    assert_eq!(s.token(1).unwrap(), t);
    assert_eq!(s.get(&t, 2).unwrap().display_name, "persisted");
    s.check().unwrap();
    drop(s);
    let foreign = fixture_path("foreign");
    let db = rusqlite::Connection::open(&foreign).unwrap();
    db.execute_batch(
        "CREATE TABLE production(secret TEXT); INSERT INTO production VALUES('keep');",
    )
    .unwrap();
    drop(db);
    let bytes = std::fs::read(&foreign).unwrap();
    assert!(Store::open(&foreign).is_err());
    assert_eq!(std::fs::read(&foreign).unwrap(), bytes);
    assert!(!foreign.with_extension("sqlite-wal").exists());
}
#[test]
fn file_identity_reuse_requires_remove_before_replacement() {
    let (mut s, t) = initial();
    let t = apply(&mut s, &t, vec![Change::Put(ent(2, 1, "old", false))]);
    let mut new = ent(2, 1, "new", false);
    new.file_id = 55u128.to_le_bytes();
    let t = apply(
        &mut s,
        &t,
        vec![Change::Remove { location: 2 }, Change::Put(new.clone())],
    );
    assert_eq!(s.get(&t, 2).unwrap().file_id, new.file_id);
    assert_eq!(s.counts(1).unwrap(), (2, 2));
}
#[test]
fn raw_case_sensitive_names_remain_distinct_no_lossy_canonicalization() {
    let (mut s, t) = initial();
    let t = apply(
        &mut s,
        &t,
        vec![
            Change::Put(ent(2, 1, "Report", false)),
            Change::Put(ent(3, 1, "report", false)),
        ],
    );
    assert_eq!(s.counts(1).unwrap(), (3, 3));
    let p = s
        .page(&t, Scope::All, 0, 50, 100, true, |name, _| name == "Report")
        .unwrap();
    assert_eq!(p.entries[0].location, 2);
    assert_eq!(p.entries.len(), 1);
}
#[test]
fn subprocess_exit_rolls_back_metadata_and_checkpoint() {
    let path = fixture_path("crash");
    let mut s = Store::create(&path).unwrap();
    let t = s.create_root(root()).unwrap();
    let t = apply(
        &mut s,
        &t,
        vec![Change::Put(ent(2, 1, "before-crash", false))],
    );
    s.checkpoint().unwrap();
    drop(s);
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_crash_writer"))
        .arg(&path)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(77));
    let mut s = Store::open(&path).unwrap();
    assert_eq!(s.token(1).unwrap(), t);
    assert_eq!(s.get(&t, 2).unwrap().display_name, "before-crash");
    s.check().unwrap();
}
#[test]
fn concurrent_readers_reject_stale_revision_and_new_read_sees_atomic_commit() {
    let path = fixture_path("connections");
    let mut a = Store::create(&path).unwrap();
    let t = a.create_root(root()).unwrap();
    let mut b = Store::open(&path).unwrap();
    let n = apply(&mut a, &t, vec![Change::Put(ent(2, 1, "new", false))]);
    assert!(matches!(b.get(&t, 2), Err(Error::Conflict)));
    assert_eq!(b.get(&n, 2).unwrap().display_name, "new");
    assert!(matches!(
        b.apply(&t, 12345, &[Change::Put(ent(3, 1, "stale", false))]),
        Err(Error::Conflict)
    ));
    assert_eq!(a.counts(1).unwrap(), (2, 2));
}
#[test]
fn sibling_collision_rolls_back_entire_batch_without_advancing_cursor() {
    let (mut s, t) = initial();
    let t = apply(
        &mut s,
        &t,
        vec![
            Change::Put(ent(2, 1, "a", false)),
            Change::Put(ent(3, 1, "b", false)),
        ],
    );
    let before = s.get(&t, 2).unwrap();
    let r = s.apply(
        &t,
        99999,
        &[
            Change::Metadata {
                file_id: 2u128.to_le_bytes(),
                metadata: Metadata {
                    size: 0,
                    ..meta(false)
                },
            },
            Change::Move {
                location: 2,
                parent: 1,
                name: wide("b"),
                display_name: "b".into(),
            },
        ],
    );
    assert!(r.is_err());
    assert_eq!(s.token(1).unwrap(), t);
    assert_eq!(s.get(&t, 2).unwrap(), before);
    s.check().unwrap();
}

#[test]
fn randomized_namespace_differential_400_transactions_1600_queries() {
    use std::collections::BTreeMap;
    let (mut s, mut t) = initial();
    let mut model: BTreeMap<i64, EntryInput> = BTreeMap::new();
    let mut rng = 0xD15EA5E5u64;
    let mut next_id = 2;
    fn random(r: &mut u64, n: usize) -> usize {
        *r = r
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((*r >> 32) as usize) % n
    }
    fn within(m: &BTreeMap<i64, EntryInput>, id: i64, ancestor: i64) -> bool {
        let mut p = id;
        while p != 1 {
            if p == ancestor {
                return true;
            }
            p = m[&p].parent;
        }
        ancestor == 1
    }
    fn expected(m: &BTreeMap<i64, EntryInput>, id: i64) -> Entry {
        let e = &m[&id];
        let mut parts = vec![e.name.clone()];
        let mut p = e.parent;
        let mut hidden = false;
        while p != 1 {
            let a = &m[&p];
            parts.push(a.name.clone());
            hidden |= a.metadata.attributes.unwrap_or(0) & 2 != 0;
            p = a.parent;
        }
        let mut path = wide("C:\\fixture");
        for n in parts.into_iter().rev() {
            path.push(92);
            path.extend(n)
        }
        Entry {
            location: id,
            parent: Some(e.parent),
            volume: u64::MAX,
            file_id: e.file_id,
            name: e.name.clone(),
            display_name: e.display_name.clone(),
            path,
            metadata: e.metadata.clone(),
            verification: e.verification.clone(),
            ancestor_hidden: hidden,
        }
    }
    for step in 0u64..400 {
        let ids: Vec<i64> = model.keys().copied().collect();
        let dirs: Vec<i64> = std::iter::once(1)
            .chain(
                model
                    .values()
                    .filter(|e| e.metadata.is_dir)
                    .map(|e| e.location),
            )
            .collect();
        let op = if ids.is_empty() {
            0
        } else {
            random(&mut rng, 6)
        };
        let change = match op {
            0 | 1 => {
                let parent = dirs[random(&mut rng, dirs.len())];
                let mut e = ent(
                    next_id,
                    parent,
                    &format!("n-{next_id}-文件-K"),
                    step % 9 == 0,
                );
                next_id += 1;
                if step % 13 == 0 {
                    e.metadata.attributes = Some(if e.metadata.is_dir { 18 } else { 34 })
                }
                if step % 11 == 0 && !e.metadata.is_dir {
                    e.name = vec![0xD800, 0xE000 + e.location as u16, 0xDC00];
                }
                if step % 7 == 0 && !e.metadata.is_dir {
                    let files: Vec<_> = model.values().filter(|e| !e.metadata.is_dir).collect();
                    if !files.is_empty() {
                        let other = files[random(&mut rng, files.len())];
                        e.file_id = other.file_id;
                        e.metadata = other.metadata.clone();
                        e.verification = Verification::DirectorySnapshot;
                    }
                }
                model.insert(e.location, e.clone());
                Change::Put(e)
            }
            2 => {
                let id = ids[random(&mut rng, ids.len())];
                let possible: Vec<_> = dirs
                    .iter()
                    .copied()
                    .filter(|p| !within(&model, *p, id))
                    .collect();
                let parent = possible[random(&mut rng, possible.len())];
                let name = format!("m-{id}-{step}");
                let e = model.get_mut(&id).unwrap();
                e.parent = parent;
                e.name = wide(&name);
                e.display_name = name.clone();
                Change::Move {
                    location: id,
                    parent,
                    name: wide(&name),
                    display_name: name,
                }
            }
            3 => {
                let id = ids[random(&mut rng, ids.len())];
                let gone: Vec<_> = model
                    .keys()
                    .copied()
                    .filter(|x| within(&model, *x, id))
                    .collect();
                for g in gone {
                    model.remove(&g);
                }
                Change::Remove { location: id }
            }
            4 | 5 => {
                let id = ids[random(&mut rng, ids.len())];
                let fid = model[&id].file_id;
                let mut m = model[&id].metadata.clone();
                m.size = step.wrapping_mul(u64::MAX / 500);
                m.created = if step % 2 == 0 { Some(step) } else { None };
                m.accessed = Some(u64::MAX - step);
                m.attributes = m.attributes.map(|a| a ^ 2);
                for e in model.values_mut().filter(|e| e.file_id == fid) {
                    e.metadata = m.clone();
                }
                Change::Metadata {
                    file_id: fid,
                    metadata: m,
                }
            }
            _ => unreachable!(),
        };
        let old = t.clone();
        t = s
            .apply(&t, t.next_usn + 7 + step as i64 * 8, &[change])
            .unwrap();
        assert!(matches!(s.get(&old, 1), Err(Error::Conflict)));
        for id in model.keys() {
            assert_eq!(
                s.get(&t, *id).unwrap(),
                expected(&model, *id),
                "transaction {step}, location {id}"
            )
        }
        for trial in 0..4 {
            let anchor = if model.is_empty() {
                1
            } else {
                let ds: Vec<_> = std::iter::once(1)
                    .chain(
                        model
                            .values()
                            .filter(|e| e.metadata.is_dir)
                            .map(|e| e.location),
                    )
                    .collect();
                ds[random(&mut rng, ds.len())]
            };
            let scope = match trial {
                0 => Scope::All,
                1 => Scope::Children(anchor),
                _ => Scope::Subtree(anchor),
            };
            let show_hidden = trial % 2 == 0;
            let matches = |name: &str| trial < 2 || name.contains('m');
            let want: Vec<_> = model
                .values()
                .filter(|e| match scope {
                    Scope::All => true,
                    Scope::Children(p) => e.parent == p,
                    Scope::Subtree(p) => e.location != p && within(&model, e.location, p),
                })
                .filter(|e| matches(&e.display_name))
                .map(|e| expected(&model, e.location))
                .filter(|e| {
                    show_hidden
                        || (!e.ancestor_hidden && e.metadata.attributes.unwrap_or(0) & 2 == 0)
                })
                .collect();
            let mut got = Vec::new();
            let mut after = 0;
            loop {
                let p = s
                    .page(&t, scope.clone(), after, 3, 5, show_hidden, |name, _| {
                        matches(name)
                    })
                    .unwrap();
                got.extend(p.entries);
                after = p.after_id;
                if p.done {
                    break;
                }
            }
            assert_eq!(got, want, "transaction {step}, query {trial}");
        }
        s.check().unwrap();
    }
}

#[test]
fn aggregate_path_budget_rejects_insert_and_rename_without_cursor_advance() {
    let mut s = Store::memory().unwrap();
    let mut r = root();
    r.anchor = wide(&format!("C:\\{}", "x".repeat(32757)));
    assert_eq!(r.anchor.len(), 32760);
    let t = s.create_root(r).unwrap();
    let t = apply(
        &mut s,
        &t,
        vec![
            Change::Put(ent(2, 1, "a", true)),
            Change::Put(ent(3, 2, "bbbb", false)),
            Change::Put(ent(4, 1, "c", true)),
        ],
    );
    assert_eq!(s.get(&t, 3).unwrap().path.len(), 32767);
    for c in [
        Change::Move {
            location: 2,
            parent: 4,
            name: wide("a"),
            display_name: "a".into(),
        },
        Change::Move {
            location: 2,
            parent: 1,
            name: wide("aa"),
            display_name: "aa".into(),
        },
        Change::Put(ent(5, 2, "ccccc", false)),
    ] {
        assert!(s.apply(&t, 999999, &[c]).is_err());
        assert_eq!(s.token(1).unwrap(), t);
        assert_eq!(s.get(&t, 3).unwrap().path.len(), 32767);
    }
    let t = apply(
        &mut s,
        &t,
        vec![Change::Move {
            location: 2,
            parent: 1,
            name: wide("z"),
            display_name: "z".into(),
        }],
    );
    assert_eq!(s.get(&t, 3).unwrap().path.len(), 32767);
}
#[test]
fn projection_byte_budget_splits_pages_without_losing_boundary_match() {
    let mut s = Store::memory().unwrap();
    let mut r = root();
    r.anchor = wide(&format!("C:\\{}", "x".repeat(32697)));
    let t = s.create_root(r).unwrap();
    let t = apply(
        &mut s,
        &t,
        (2..102)
            .map(|i| Change::Put(ent(i, 1, &format!("item{i}"), false)))
            .collect(),
    );
    let first = s
        .page(&t, Scope::All, 0, 256, 8192, true, |_, _| true)
        .unwrap();
    assert!(first.entries.len() < 100);
    assert!(!first.done);
    let second = s
        .page(&t, Scope::All, first.after_id, 256, 8192, true, |_, _| true)
        .unwrap();
    assert!(second.done);
    let ids: Vec<_> = first
        .entries
        .into_iter()
        .chain(second.entries)
        .map(|e| e.location)
        .collect();
    assert_eq!(ids, (2..102).collect::<Vec<_>>());
}
#[test]
fn text_and_anchor_payload_caps_reject_before_commit() {
    let (mut s, t) = initial();
    let mut e = ent(2, 1, "file", false);
    e.display_name = "x".repeat(131069);
    assert!(s.apply(&t, 999, &[Change::Put(e)]).is_err());
    let mut e = ent(2, 1, "file", false);
    e.verification = Verification::Failed("x".repeat(16385));
    assert!(s.apply(&t, 999, &[Change::Put(e)]).is_err());
    assert_eq!(s.token(1).unwrap(), t);
    let mut r = root();
    r.id = 2;
    r.root_location = 2;
    r.anchor = vec![97; 32768];
    assert!(s.create_root(r).is_err());
    assert!(matches!(s.token(2), Err(Error::NotFound)));
}
#[test]
fn unchanged_entry_put_only_writes_checkpoint() {
    let (mut s, t) = initial();
    let e = ent(2, 1, "same", false);
    let t = apply(&mut s, &t, vec![Change::Put(e.clone())]);
    let before = s.changed_rows_since_open();
    let t = apply(&mut s, &t, vec![Change::Put(e)]);
    assert_eq!(s.changed_rows_since_open() - before, 1);
    assert_eq!(s.get(&t, 2).unwrap().display_name, "same");
}
#[test]
fn concurrent_counts_are_one_snapshot() {
    use std::sync::{Arc, atomic::AtomicBool};
    let path = fixture_path("counts");
    let mut reader = Store::create(&path).unwrap();
    let token = reader.create_root(root()).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let worker_done = done.clone();
    let writer = std::thread::spawn(move || {
        let mut s = Store::open(&path).unwrap();
        let mut t = token;
        for _ in 0..100 {
            t = apply(&mut s, &t, vec![Change::Put(ent(2, 1, "temp", false))]);
            t = apply(&mut s, &t, vec![Change::Remove { location: 2 }]);
        }
        worker_done.store(true, Ordering::SeqCst);
    });
    let mut reads = 0;
    while !done.load(Ordering::SeqCst) || reads < 1000 {
        let (a, b) = reader.counts(1).unwrap();
        assert_eq!(a, b);
        assert!([1, 2].contains(&a));
        reads += 1;
    }
    writer.join().unwrap();
    assert_eq!(reader.counts(1).unwrap(), (1, 1));
}
#[test]
fn last_link_removed_then_same_file_id_new_kind_is_allowed() {
    let (mut s, t) = initial();
    let t = apply(&mut s, &t, vec![Change::Put(ent(2, 1, "old", false))]);
    let replacement = ent(2, 1, "new-dir", true);
    let t = apply(
        &mut s,
        &t,
        vec![Change::Remove { location: 2 }, Change::Put(replacement)],
    );
    assert!(s.get(&t, 2).unwrap().metadata.is_dir);
    s.check().unwrap();
}

#[test]
fn tokens_from_recreated_store_are_not_reused() {
    let (mut a, ta) = initial();
    let (mut b, tb) = initial();
    assert_ne!(ta.store_identity, tb.store_identity);
    assert!(matches!(b.apply(&ta, 9999, &[]), Err(Error::Conflict)));
    assert!(matches!(a.get(&tb, 1), Err(Error::Conflict)));
    assert_eq!(b.token(1).unwrap(), tb);
}
#[test]
fn prior_experimental_schema_is_rejected_without_modification() {
  for version in [1, 2, 3] {
    let path = fixture_path(&format!("version{version}"));
    let s = Store::create(&path).unwrap();
    s.checkpoint().unwrap();
    drop(s);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(&format!("PRAGMA user_version={version}; PRAGMA wal_checkpoint(TRUNCATE)"))
        .unwrap();
    drop(db);
    let bytes = std::fs::read(&path).unwrap();
    assert!(Store::open(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
  }
}

#[test]
fn malformed_store_identity_is_rejected_before_wal_or_header_changes() {
    for (label, sql) in [
        ("missing", "DROP TABLE store_identity"),
        ("empty", "DELETE FROM store_identity"),
        (
            "multiple",
            "INSERT INTO store_identity VALUES(randomblob(16))",
        ),
        (
            "wrong-length",
            "PRAGMA ignore_check_constraints=ON; DELETE FROM store_identity; INSERT INTO store_identity VALUES(X'AB')",
        ),
    ] {
        let path = fixture_path(label);
        let s = Store::create(&path).unwrap();
        s.checkpoint().unwrap();
        drop(s);
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("PRAGMA journal_mode=DELETE").unwrap();
        db.execute_batch(sql).unwrap();
        drop(db);
        let bytes = std::fs::read(&path).unwrap();
        assert!(Store::open(&path).is_err(), "{label}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "{label}");
        assert!(!path.with_extension("sqlite-wal").exists());
    }
}
