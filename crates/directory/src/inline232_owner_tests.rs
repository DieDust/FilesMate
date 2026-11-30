//! Cleanup must be justified by this pool's actual create-new receipts.
use super::*;

fn spill_paths(directory: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    (0..=inline_scan231::ROW_LIMIT).map(move |index| directory.join(format!("spill-{index}")))
}

fn create_spill_entries(directory: &Path) {
    for path in spill_paths(directory) {
        fs::File::create(path).unwrap();
    }
}

#[test]
fn inline_only_pool_does_not_remove_unowned_files_or_directory() {
    let _mode = inline_scan231::test_mode(true);
    let (sample, catalog, id, pool) = inline231_tests::fixture();
    let st = inline231_tests::stage(&sample, &catalog, id, &pool, 1);
    assert!(st.inline.is_some());
    let root = pool.root().to_path_buf();
    assert!(!root.exists());
    fs::create_dir(&root).unwrap();
    let file = root.join("slot-0.sqlite");
    let journal = root.join("slot-0.sqlite-journal");
    fs::write(&file, b"external-owned-fixture-file").unwrap();
    fs::write(&journal, b"external-owned-fixture-journal").unwrap();
    drop(st);
    drop(pool);
    assert_eq!(fs::read(&file).unwrap(), b"external-owned-fixture-file");
    assert_eq!(fs::read(&journal).unwrap(), b"external-owned-fixture-journal");
    assert!(root.is_dir());
}

#[test]
fn failed_pool_initialisation_does_not_remove_preexisting_empty_directory() {
    let _mode = inline_scan231::test_mode(true);
    let (sample, catalog, id, pool) = inline231_tests::fixture();
    create_spill_entries(&sample.0.join("root"));
    let root = pool.root().to_path_buf();
    fs::create_dir(&root).unwrap();
    let entry = catalog.entry(id).unwrap();
    let mut loan = pool.take().unwrap();
    loan.bind(crate::io_pool::JobMeta { id: 1, ticket: Ticket { session: 231, lane: Lane::Directory, generation: 1 }, work: Some((id, -1)) }, &entry);
    assert!(prepare_scan_pooled(entry, sample.0.join("unused.sqlite"), &Cancel::default(), true, Some(loan)).is_err());
    drop(pool);
    assert!(root.is_dir(), "create_dir failed; no directory ownership was acquired");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
}

#[test]
fn mixed_pool_cleans_owned_slot_but_preserves_unowned_inline_slot() {
    let _mode = inline_scan231::test_mode(true);
    let (sample, mut catalog, id, pool) = inline231_tests::fixture();
    let small = inline231_tests::stage(&sample, &catalog, id, &pool, 1);
    assert!(small.inline.is_some());
    create_spill_entries(&sample.0.join("root"));
    let disk = inline231_tests::stage(&sample, &catalog, id, &pool, 2);
    assert!(disk.inline.is_none());
    let owned = disk.file.clone();
    let root = pool.root().to_path_buf();
    let unowned = small.file.clone();
    fs::write(&unowned, b"not-created-by-this-pool").unwrap();
    catalog.apply_scan_publication(id, disk, &Cancel::default(), true).unwrap();
    drop(small);
    pool.close();
    drop(pool);
    assert!(!owned.exists());
    assert_eq!(fs::read(&unowned).unwrap(), b"not-created-by-this-pool");
    assert!(root.exists());
}

#[test]
fn file_then_inline_reuse_still_releases_actual_owned_file_and_directory() {
    let _mode = inline_scan231::test_mode(true);
    let (sample, mut catalog, id, pool) = inline231_tests::fixture();
    let directory = sample.0.join("root");
    create_spill_entries(&directory);
    let disk = inline231_tests::stage(&sample, &catalog, id, &pool, 1);
    let owned = disk.file.clone();
    let root = pool.root().to_path_buf();
    assert!(disk.inline.is_none());
    catalog.apply_scan_publication(id, disk, &Cancel::default(), true).unwrap();
    for path in spill_paths(&directory) {
        fs::remove_file(path).unwrap();
    }
    let small = inline231_tests::stage(&sample, &catalog, id, &pool, 2);
    assert!(small.inline.is_some());
    catalog.apply_scan_publication(id, small, &Cancel::default(), true).unwrap();
    drop(pool);
    assert!(!owned.exists());
    assert!(!root.exists());
}
