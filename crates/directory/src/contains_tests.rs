//! Real catalog/SQLite membership checks without filesystem or native I/O.
use super::*;
use std::sync::{Arc, atomic::{AtomicUsize, Ordering as AtomicOrdering}};

fn node(catalog: &Catalog, id: i64, parent: Option<RowId>) -> RowId {
    let name = format!("owned-node-{id}");
    let path = PathBuf::from(format!("C:/owned-contains/{name}"));
    catalog.db.execute(
        "INSERT INTO node(id,parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state) VALUES(?1,?2,?3,?4,?5,?5,'',1,?1,1,0,0,0,?6)",
        params![id, parent.map(|row| row.0), raw(&path), raw(Path::new(&name)), name, state_text(&LoadState::Complete)],
    ).unwrap();
    RowId(id)
}

fn reference(catalog: &Catalog, root: RowId, target: RowId) -> bool {
    catalog.db.query_row(
        "WITH RECURSIVE subtree(id) AS(VALUES(?1) UNION SELECT n.id FROM node n JOIN subtree s ON n.parent=s.id) SELECT EXISTS(SELECT 1 FROM subtree WHERE id=?2)",
        params![root.0, target.0], |row| row.get(0),
    ).unwrap()
}

#[test]
fn r34_contains_matches_actual_catalog_roots_descendants_siblings_and_unrelated_nodes() {
    let catalog = Catalog::open(Path::new(":memory:")).unwrap();
    let root = node(&catalog, 1, None);
    let child = node(&catalog, 2, Some(root));
    let leaf = node(&catalog, 3, Some(child));
    let sibling = node(&catalog, 4, Some(root));
    let other = node(&catalog, 5, None);
    let other_child = node(&catalog, 6, Some(other));
    for source in [root, child, leaf, sibling, other, other_child] {
        for target in [root, child, leaf, sibling, other, other_child, RowId(999)] {
            assert_eq!(catalog.contains(source, target).unwrap(), reference(&catalog, source, target),
                "membership differs for {source:?} -> {target:?}");
        }
    }
    assert!(catalog.contains(root, root).unwrap());
    assert!(catalog.contains(root, leaf).unwrap());
    assert!(!catalog.contains(child, sibling).unwrap());
    assert!(!catalog.contains(RowId(999), leaf).unwrap());
}

#[test]
fn r34_contains_follows_reparented_row_identity_and_ignores_renamed_path_text() {
    let catalog = Catalog::open(Path::new(":memory:")).unwrap();
    let first = node(&catalog, 1, None);
    let nested = node(&catalog, 2, Some(first));
    let leaf = node(&catalog, 3, Some(nested));
    let second = node(&catalog, 4, None);
    assert!(catalog.contains(first, leaf).unwrap());
    catalog.db.execute("UPDATE node SET parent=?1,path=?2,name='renamed-owned-node' WHERE id=?3",
        params![second.0, raw(Path::new("C:/owned-contains/renamed")), nested.0]).unwrap();
    assert!(!catalog.contains(first, leaf).unwrap());
    assert!(catalog.contains(second, leaf).unwrap());
    assert!(catalog.contains(nested, leaf).unwrap());
    assert_eq!(catalog.entry(nested).unwrap().file.id.object, nested.0 as u64);
}

fn counted(catalog: &Catalog, root: RowId, target: RowId) -> (bool, usize) {
    let steps = Arc::new(AtomicUsize::new(0));
    let observed = steps.clone();
    catalog.db.progress_handler(1, Some(move || {
        observed.fetch_add(1, AtomicOrdering::Relaxed) > 100_000
    }));
    let result = catalog.contains(root, target);
    catalog.db.progress_handler(0, None::<fn() -> bool>);
    (result.unwrap(), steps.load(AtomicOrdering::Relaxed))
}

#[test]
fn r34_contains_cycles_terminate_without_a_reachable_root() {
    let catalog = Catalog::open(Path::new(":memory:")).unwrap();
    let first = node(&catalog, 1, None);
    let second = node(&catalog, 2, Some(first));
    let unrelated = node(&catalog, 3, None);
    catalog.db.execute("UPDATE node SET parent=?1 WHERE id=?2", params![second.0, first.0]).unwrap();
    assert!(!counted(&catalog, unrelated, second).0);
    assert!(counted(&catalog, first, second).0);
    catalog.db.execute("UPDATE node SET parent=id WHERE id=?1", [second.0]).unwrap();
    assert!(!counted(&catalog, unrelated, first).0);
}

#[test]
fn r34_contains_vm_work_does_not_scale_with_unrelated_siblings() {
    let catalog = Catalog::open(Path::new(":memory:")).unwrap();
    let root = node(&catalog, 1, None);
    let parent = node(&catalog, 2, Some(root));
    let leaf = node(&catalog, 3, Some(parent));
    let (included, baseline) = counted(&catalog, root, leaf);
    assert!(included);
    let transaction = catalog.db.unchecked_transaction().unwrap();
    for id in 100..4196 { node(&catalog, id, Some(root)); }
    transaction.commit().unwrap();
    let (included, wide) = counted(&catalog, root, leaf);
    assert!(included);
    assert!(wide <= baseline * 2 + 64,
        "membership scanned unrelated siblings: baseline={baseline}, wide={wide}");
    eprintln!("R34_CONTAINS_SQLITE_VM baseline={baseline} wide_4096_siblings={wide}");
}
