//! Isolated tests. Run only after review, with an explicit private test root.
use super::*;
use std::{collections::BTreeMap, sync::atomic::{AtomicU64, Ordering}};

fn fixture(name: &str) -> PathBuf {
    let base = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT")
        .expect("FM_PRIVATE_READ_TEST_ROOT must name an owned isolated fixture directory"));
    let scope = ReadScope::private(vec![base.clone()]).unwrap();
    let _base = scope.authorize(&base).unwrap();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = base.join(format!("fresh-r08-{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir(&path).unwrap();
    // Retain fixtures for review. Never recursively clean any configured path.
    path
}
fn snapshot(path: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, path: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for child in fs::read_dir(path).unwrap() {
            let child = child.unwrap();
            if child.file_type().unwrap().is_dir() { walk(root, &child.path(), files); }
            else { files.insert(child.path().strip_prefix(root).unwrap().to_path_buf(), fs::read(child.path()).unwrap()); }
        }
    }
    let mut files = BTreeMap::new(); walk(path, path, &mut files); files
}
#[test]
fn configured_and_fallback_choose_same_sibling() {
    let data = Path::new(r"C:\owned\profile\data");
    let cache = data.join(r"directories-v2\process-42");
    assert_eq!(select(&cache, Some(data), None).unwrap(), data.join(DIRECTORY));
    assert_eq!(select(&cache, None, None).unwrap(), data.join(DIRECTORY));
}
#[test]
fn internal_development_fallback_is_lexically_resolved() {
    let cache = Path::new(r"C:\owned\workspace\crates\application\..\..\cache\directories-v2\process-42");
    assert_eq!(select(cache, None, None).unwrap(), Path::new(r"C:\owned\workspace\cache").join(DIRECTORY));
}
#[test]
fn custom_data_root_wins_over_unrelated_directory_cache() {
    assert_eq!(select(Path::new(r"C:\other\directories-v2\process-1"), Some(Path::new(r"D:\chosen\profile")), None).unwrap(), Path::new(r"D:\chosen\profile").join(DIRECTORY));
}
#[test]
fn custom_index_retains_volume_and_parent_not_legacy_contents() {
    let custom = Path::new(r"D:\chosen\my-index");
    let expected = PathBuf::from(r"D:\chosen\my-index.filesmate-fresh-r08");
    let cache = Path::new(r"C:\profile\data\directories-v2\process-1");
    for _ in 0..3 { assert_eq!(select(cache, None, Some(custom)).unwrap(), expected); }
    assert_eq!(expected.parent(), custom.parent()); assert!(!expected.starts_with(custom));
}
#[test]
fn invalid_custom_paths_fail_without_fallback() {
    let data = Path::new(r"C:\owned\data"); let cache = data.join(r"directories-v2\process-1");
    for custom in ["", "relative", r"C:\", r"C:relative", r"\relative", r"C:\root-level", r"\\server\share\cache", r"\\?\C:\owned\cache", r"C:\owned\..\cache", r"C:\owned\.\cache", r"C:\owned\cache.", r"C:\owned\cache ", r"C:\owned\cache:stream", r"C:\owned\NUL", r"C:\owned\bad*name"] {
        assert!(select(&cache, Some(data), Some(Path::new(custom))).is_err(), "{custom}");
    }
}
#[test]
fn invalid_configured_root_and_shallow_fallback_refuse() {
    let cache = Path::new(r"C:\owned\data\directories-v2\process-1");
    for data in ["relative", r"C:\", r"C:\owned\..\data"] { assert!(select(cache, Some(Path::new(data)), None).is_err()); }
    assert!(select(Path::new("cache"), None, None).is_err());
    assert!(select(Path::new(r"C:\cache"), None, None).is_err());
}
#[test]
fn custom_nested_under_default_legacy_is_rejected_case_insensitively() {
    let data = Path::new(r"C:\owned\data"); let cache = data.join(r"directories-v2\process-1");
    assert!(select(&cache, Some(data), Some(Path::new(r"C:\OWNED\DATA\SEARCH-V4\nested"))).is_err());
}
#[test]
fn first_creation_and_restart_reuse_exact_owned_generation() {
    let base = fixture("restart"); let path = base.join(DIRECTORY);
    let first = prepare(&path, &ReadScope::ordinary()).unwrap().unwrap();
    let before = snapshot(&path); assert_eq!(before.len(), 1); assert!(!path.join("index-v4.sqlite").exists());
    drop(first);
    let _second = prepare(&path, &ReadScope::ordinary()).unwrap().unwrap();
    assert_eq!(snapshot(&path), before);
}
#[test]
fn unowned_empty_directory_is_not_adopted_and_has_recovery_hint() {
    let base = fixture("empty-conflict"); let path = base.join(DIRECTORY); fs::create_dir(&path).unwrap();
    let err = prepare(&path, &ReadScope::ordinary()).err().unwrap();
    assert!(err.contains("manually remove only that empty directory"));
    assert!(snapshot(&path).is_empty());
}
#[test]
fn foreign_sqlite_directory_and_file_targets_are_unchanged() {
    let base = fixture("foreign"); let path = base.join(DIRECTORY); fs::create_dir(&path).unwrap();
    fs::write(path.join("index-v4.sqlite"), b"foreign SQLite bytes").unwrap();
    let before = snapshot(&path); assert!(prepare(&path, &ReadScope::ordinary()).is_err()); assert_eq!(snapshot(&path), before);
    let file = base.join("file-target"); fs::write(&file, b"not a directory").unwrap();
    assert!(prepare(&file, &ReadScope::ordinary()).is_err()); assert_eq!(fs::read(file).unwrap(), b"not a directory");
}
#[test]
fn copied_or_corrupt_marker_cannot_claim_another_directory() {
    let base = fixture("marker"); let first = base.join("first");
    drop(prepare(&first, &ReadScope::ordinary()).unwrap());
    let second = base.join("second"); fs::create_dir(&second).unwrap();
    fs::copy(first.join(MARKER), second.join(MARKER)).unwrap();
    let before = snapshot(&second); assert!(prepare(&second, &ReadScope::ordinary()).is_err()); assert_eq!(snapshot(&second), before);
    fs::write(first.join(MARKER), b"wrong generation").unwrap();
    let before = snapshot(&first); assert!(prepare(&first, &ReadScope::ordinary()).is_err()); assert_eq!(snapshot(&first), before);
}
#[test]
fn missing_parent_refuses_without_creating_fallback() {
    let base = fixture("missing-parent"); let path = base.join("absent").join(DIRECTORY);
    assert!(prepare(&path, &ReadScope::ordinary()).is_err()); assert!(!base.join("absent").exists());
}
#[test]
fn private_scope_does_not_touch_generation_or_legacy() {
    let base = fixture("private"); let root = base.join("source"); fs::create_dir(&root).unwrap();
    let private = ReadScope::private(vec![root]).unwrap();
    let path = base.join("missing-parent").join(DIRECTORY); let before = snapshot(&base);
    assert!(prepare(&path, &private).unwrap().is_none()); assert_eq!(snapshot(&base), before);
}
#[test]
fn guard_pins_directory_and_marker_but_allows_worker_owner_lock() {
    use std::os::windows::fs::OpenOptionsExt;
    let base = fixture("pin"); let path = base.join(DIRECTORY);
    let guard = prepare(&path, &ReadScope::ordinary()).unwrap();
    assert!(fs::rename(&path, base.join("moved")).is_err());
    assert!(fs::write(path.join(MARKER), b"replace").is_err());
    let owner = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(path.join("owner.lock")).unwrap();
    assert!(fs::OpenOptions::new().read(true).write(true).share_mode(0).open(path.join("owner.lock")).is_err());
    drop(owner); drop(guard);
    fs::rename(&path, base.join("moved")).unwrap();
}
#[test]
fn hard_link_marker_is_rejected_without_writes() {
    let base = fixture("hardlink"); let path = base.join(DIRECTORY);
    drop(prepare(&path, &ReadScope::ordinary()).unwrap());
    fs::hard_link(path.join(MARKER), base.join("marker-alias")).unwrap();
    let before = snapshot(&base); assert!(prepare(&path, &ReadScope::ordinary()).is_err()); assert_eq!(snapshot(&base), before);
}
#[test]
fn legacy_quota_settings_bookmarks_tags_and_directory_cache_remain_byte_identical() {
    let base = fixture("legacy-quota"); let old = base.join("search-v4"); fs::create_dir(&old).unwrap();
    let db = rusqlite::Connection::open(old.join("index-v4.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE metadata(key TEXT PRIMARY KEY,value INTEGER); INSERT INTO metadata VALUES('schema',4),('main_budget_pages',131072); CREATE TABLE retained_roots(path TEXT); INSERT INTO retained_roots VALUES('old root');").unwrap(); drop(db);
    for (file, bytes) in [("settings-v1/settings.sqlite", b"settings and bookmarks".as_slice()), ("metadata-v1/tags.sqlite3", b"persistent tags".as_slice()), ("directories-v2/old-process/cache", b"old directory cache".as_slice())] {
        let file = base.join(file); fs::create_dir_all(file.parent().unwrap()).unwrap(); fs::write(file, bytes).unwrap();
    }
    let old_bytes = snapshot(&base);
    let chosen = select(&base.join("directories-v2/new-process"), Some(&base), None).unwrap();
    let guard = prepare(&chosen, &ReadScope::ordinary()).unwrap();
    // This opens only an owned synthetic new cache; no worker EXE is launched.
    let store = crate::Store::open(&chosen).unwrap();
    assert_eq!(store.db.query_row("SELECT count(*) FROM metadata WHERE key='main_budget_pages'", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
    assert_eq!(store.db.query_row("SELECT count(*) FROM roots", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
    drop(store); drop(guard);
    let all_after = snapshot(&base);
    for (path, bytes) in old_bytes { assert_eq!(all_after.get(&path), Some(&bytes), "{}", path.display()); }
    assert!(!old.join("owner.lock").exists()); assert!(!old.join(MARKER).exists());
}
#[test]
fn custom_existing_old_cache_is_never_opened() {
    let base = fixture("custom-old"); let old = base.join("custom-index"); fs::create_dir(&old).unwrap();
    fs::write(old.join("index-v4.sqlite"), b"unreadable-as-SQLite old cache").unwrap();
    let before = snapshot(&old);
    let path = select(&base.join("directories-v2/process-1"), Some(&base), Some(&old)).unwrap();
    let _guard = prepare(&path, &ReadScope::ordinary()).unwrap();
    assert_eq!(snapshot(&old), before); assert_eq!(path.parent(), old.parent()); assert!(!path.starts_with(&old));
}

#[test]
fn exclusive_directory_reader_refuses_generation_without_fallback() {
    use std::os::windows::fs::OpenOptionsExt;
    let base = fixture("exclusive-reader"); let path = base.join(DIRECTORY);
    // READ_ATTRIBUTES alone does not establish a Windows sharing conflict.
    // Include LIST_DIRECTORY, matching the actual admission access mask.
    let block = fs::OpenOptions::new().access_mode(0x00100081).share_mode(0)
        .custom_flags(0x02000000 | 0x00200000).open(&base).unwrap();
    // Establish the injected sharing denial before testing application behavior.
    // These are the root and retained-chain share modes used by admission.
    for share in [3, 1] {
        let denied = fs::OpenOptions::new().access_mode(0x00100081).share_mode(share)
            .custom_flags(0x02000000 | 0x00200000).open(&base).unwrap_err();
        assert_eq!(denied.raw_os_error(), Some(32), "expected ERROR_SHARING_VIOLATION");
    }
    assert!(prepare(&path, &ReadScope::ordinary()).is_err()); assert!(!path.exists());
    drop(block);
    // Enumeration also needs read access, so inspect for fallback outputs only
    // after releasing the deliberately exclusive parent handle.
    assert!(fs::read_dir(&base).unwrap().next().is_none(), "no fallback output may be created");
    let _guard = prepare(&path, &ReadScope::ordinary()).unwrap().expect("ordinary generation guard");
    assert!(path.join(MARKER).is_file(), "same-path admission recovers after the reader closes");
}
#[test]
#[ignore = "Requires permission to create a symlink in the owned isolated fixture"]
fn reparse_parent_cannot_redirect_generation_creation() {
    let base = fixture("reparse-parent"); let real = base.join("real"); fs::create_dir(&real).unwrap();
    let alias = base.join("alias"); std::os::windows::fs::symlink_dir(&real, &alias).unwrap();
    assert!(prepare(&alias.join(DIRECTORY), &ReadScope::ordinary()).is_err());
    assert!(snapshot(&real).is_empty());
}
#[test]
#[ignore = "Requires permission to create a symlink in the owned isolated fixture"]
fn reparse_target_cannot_claim_foreign_directory() {
    let base = fixture("reparse-target"); let real = base.join("real"); fs::create_dir(&real).unwrap();
    fs::write(real.join("index-v4.sqlite"), b"foreign target bytes").unwrap();
    let alias = base.join(DIRECTORY); std::os::windows::fs::symlink_dir(&real, &alias).unwrap();
    let before = snapshot(&real); assert!(prepare(&alias, &ReadScope::ordinary()).is_err()); assert_eq!(snapshot(&real), before);
}

#[test]
fn atomic_create_handle_prevents_replacement_before_admission() {
    let base = fixture("atomic-create");
    let scope = ReadScope::private(vec![base.clone()]).unwrap();
    let lease = scope.authorize(&base).unwrap(); let id = lease.inspect(&base).unwrap().file.id;
    let path = base.join(DIRECTORY);
    let handle = native::create_directory(&base, id, std::ffi::OsStr::new(DIRECTORY)).unwrap();
    // This is exactly the formerly unprotected interval before authorize(path).
    assert!(fs::rename(&path, base.join("replaced")).is_err());
    assert!(fs::remove_dir(&path).is_err());
    let admitted = scope.authorize(&path).unwrap();
    assert_eq!(fm_platform_windows::identity(&handle).unwrap(), admitted.inspect(&path).unwrap().file.id);
    assert_eq!(native::create_directory(&base, id, std::ffi::OsStr::new(DIRECTORY)).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
}
