use super::*;
use rusqlite::params;
pub(crate) fn fixture(label: &str) -> PathBuf {
    let parent = std::env::var_os("FM_TAG_SORT_TEST_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("filesmate-tag-sort-fixtures"));
    assert!(parent.is_absolute(), "owned fixture root must be absolute");
    let path = parent.join(format!(
        "{}-{}-{}",
        label,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}
// Only seed the external application's synthetic catalog with SQLite. The
// index under test must use its actual disk admission and read-only attachment.
pub(crate) fn catalog(root: &Path) -> rusqlite::Connection {
    std::fs::create_dir_all(root.join("metadata-v1")).unwrap();
    let db = rusqlite::Connection::open(root.join("metadata-v1/tags.sqlite3")).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL;CREATE TABLE state(singleton INTEGER PRIMARY KEY,revision INTEGER NOT NULL);INSERT INTO state VALUES(1,1);CREATE TABLE tag(id INTEGER PRIMARY KEY,name TEXT,name_key TEXT,color INTEGER,position INTEGER);CREATE TABLE file(identity TEXT PRIMARY KEY,located TEXT);CREATE TABLE assignment(file_key TEXT,tag_id INTEGER,PRIMARY KEY(file_key,tag_id));PRAGMA application_id=1179472967;PRAGMA user_version=1;").unwrap();
    for (id, name, pos) in [(1, "Group 10", 0), (2, "Group 2", 1), (3, "Alpha", 2)] {
        db.execute(
            "INSERT INTO tag VALUES(?1,?2,?2,0,?3)",
            params![id, name, pos],
        )
        .unwrap();
    }
    db
}
fn disk_index(root: &Path) -> Connection {
    use crate::capacity_runtime::{Role, callers::open_for_cache};
    let path = root.join("fixture.sqlite");
    let db = open_for_cache(root, &path, Role::Main).unwrap();
    db.execute_batch(crate::capacity_runtime::bundled::SETTINGS).unwrap();
    db.execute_batch(crate::capacity_runtime::MAIN_SCHEMA).unwrap();
    db.execute("INSERT INTO metadata VALUES('retained',42)", []).unwrap();
    db
}
#[test]
fn private_memory_index_refuses_to_attach_disk_tags() {
    let root = fixture("private");
    let _writer = catalog(&root);
    let db = Connection::open_in_memory().unwrap();
    install(&db).unwrap();
    assert!(Catalog::new(Some(root)).current(&db).unwrap_err().contains("私密"));
}
#[test]
fn tag_catalog_is_readonly_live_and_preserves_index_data() {
    let root = fixture("标签 # percent% ' data");
    let writer = catalog(&root);
    let key = format!("{:016x}:{:016x}", u64::MAX, u64::MAX);
    writer
        .execute("INSERT INTO assignment VALUES(?1,1)", [&key])
        .unwrap();
    writer
        .execute("INSERT INTO assignment VALUES(?1,3)", [&key])
        .unwrap();
    let db = disk_index(&root);
    install(&db).unwrap();
    let mut reader = Catalog::new(Some(root));
    assert_eq!(reader.current(&db).unwrap(), 1);
    let actual: String = db
        .query_row(
            "SELECT sort_key FROM fm_tag_sort WHERE file_key=fm_tag_key(?1)",
            [format!("{}:{}", u64::MAX, u64::MAX)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(actual, "Group 10\u{1f}Alpha");
    assert!(
        db.execute("UPDATE fm_tag_catalog.tag SET name='must not write'", [])
            .is_err()
    );
    writer.execute_batch("BEGIN;UPDATE tag SET name='Beta' WHERE id=1;UPDATE state SET revision=revision+1;COMMIT").unwrap();
    assert!(reader.poll(&db));
    assert_eq!(reader.current(&db).unwrap(), 2);
    let actual: String = db
        .query_row(
            "SELECT sort_key FROM fm_tag_sort WHERE file_key=?1",
            [&key],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(actual, "Beta\u{1f}Alpha");
    writer
        .execute_batch(
            "BEGIN;DELETE FROM assignment WHERE tag_id=3;UPDATE tag SET position=-1 WHERE id=2",
        )
        .unwrap();
    writer
        .execute("INSERT INTO assignment VALUES(?1,2)", [&key])
        .unwrap();
    writer
        .execute_batch("UPDATE state SET revision=revision+1;COMMIT")
        .unwrap();
    assert_eq!(reader.current(&db).unwrap(), 3);
    let changed: String = db
        .query_row(
            "SELECT sort_key FROM fm_tag_sort WHERE file_key=?1",
            [&key],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(changed, "Group 2\u{1f}Beta");
    assert_eq!(
        db.query_row("SELECT value FROM metadata WHERE key='retained'", [], |r| r.get::<_, i32>(0))
            .unwrap(),
        42
    );
    assert_eq!(compare("Group 2", "Group 10"), Ordering::Less);
    assert_eq!(compare("Alpha", "Alpha\u{1f}Group 2"), Ordering::Less);
    assert_eq!(compare("", "Alpha"), Ordering::Less);
    assert!(tag_key("wrong:identity").is_none());
    println!(
        "EVIDENCE tag_readonly=true live_rename=true index_sentinel_preserved=true raw_u64_identity=true unicode_uri=true"
    );
}
#[test]
fn tag_unknown_or_unbound_catalog_never_silently_becomes_sorted_data() {
    let root = fixture("unknown");
    let db = disk_index(&root);
    install(&db).unwrap();
    assert!(
        Catalog::default()
            .current(&db)
            .unwrap_err()
            .contains("未绑定")
    );
    assert_eq!(Catalog::new(Some(root.clone())).current(&db).unwrap(), 0);
    std::fs::create_dir(root.join("metadata-v1")).unwrap();
    let path = root.join("metadata-v1/tags.sqlite3");
    let other = rusqlite::Connection::open(&path).unwrap();
    other
        .execute_batch("CREATE TABLE untouched(value);INSERT INTO untouched VALUES(7)")
        .unwrap();
    drop(other);
    let before = std::fs::read(&path).unwrap();
    assert!(
        Catalog::new(Some(root))
            .current(&db)
            .unwrap_err()
            .contains("未知")
    );
    assert_eq!(std::fs::read(path).unwrap(), before);
}
