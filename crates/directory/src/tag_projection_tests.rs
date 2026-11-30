use super::*;
use crate::catalog::sort_metadata_tests::{Fixture, entry, seed, tag_writer};
use fm_contracts::*;
use rusqlite::params;

#[test]
fn directory_sort_tag_reader_is_readonly_live_and_uses_unsigned_id_bits() {
    let f = Fixture::new("tag-\u{6807}\u{7b7e}-#percent%quote'");
    let writer = tag_writer(&f.0);
    let key = format!("{:016x}:{:016x}", u64::MAX, u64::MAX);
    writer
        .execute("INSERT INTO assignment VALUES(?1,1)", [&key])
        .unwrap();
    writer
        .execute("INSERT INTO assignment VALUES(?1,3)", [&key])
        .unwrap();
    let db = Connection::open_in_memory().unwrap();
    install(&db).unwrap();
    let mut reader = Catalog::new(Some(f.0.clone()));
    assert_eq!(reader.current(&db).unwrap(), 1);
    let got: String = db
        .query_row(
            "SELECT sort_key FROM fm_tag_sort WHERE file_key=fm_tag_key(?1,?2)",
            params![-1i64, -1i64],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(got, "Group 10\u{1f}Alpha");
    assert!(
        db.execute("UPDATE fm_tag_catalog.tag SET name='must never write'", [])
            .is_err()
    );
    writer.execute_batch("BEGIN;UPDATE tag SET name='Beta' WHERE id=1;UPDATE state SET revision=revision+1;COMMIT").unwrap();
    assert!(reader.poll(&db));
    assert_eq!(reader.current(&db).unwrap(), 2);
    let got: String = db
        .query_row(
            "SELECT sort_key FROM fm_tag_sort WHERE file_key=?1",
            [key],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(got, "Beta\u{1f}Alpha");
    assert_eq!(compare("Group 2", "Group 10"), Ordering::Less);
}

#[test]
fn directory_sort_unknown_or_unbound_tag_store_never_becomes_untagged() {
    let f = Fixture::new("bad-tags");
    let db = Connection::open_in_memory().unwrap();
    install(&db).unwrap();
    assert!(Catalog::default().current(&db).is_err());
    assert_eq!(Catalog::new(Some(f.0.clone())).current(&db).unwrap(), 0);
    std::fs::create_dir(f.0.join("metadata-v1")).unwrap();
    let path = f.0.join("metadata-v1/tags.sqlite3");
    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch("CREATE TABLE retained(value);INSERT INTO retained VALUES(7)")
        .unwrap();
    drop(writer);
    let before = std::fs::read(&path).unwrap();
    assert!(Catalog::new(Some(f.0.clone())).current(&db).is_err());
    assert_eq!(std::fs::read(path).unwrap(), before);
}

#[test]
fn directory_sort_tags_cover_full_projection_and_live_rename_preserves_untagged() {
    let f = Fixture::new("tag-pages");
    let writer = tag_writer(&f.0.join("profile"));
    let mut c = crate::catalog::Catalog::open_with_tag_catalog(
        Path::new(":memory:"),
        Some(f.0.join("profile")),
    )
    .unwrap();
    let mut rows = Vec::new();
    for n in 0..300u64 {
        let mut e = entry(n + 2, f.0.join(format!("item-{n}.txt")), false);
        e.name = format!("item-{n}.txt");
        if n > 0 {
            writer
                .execute(
                    "INSERT INTO assignment VALUES(?1,?2)",
                    params![
                        format!("{:016x}:{:016x}", 1, n + 2),
                        if n % 2 == 0 { 1 } else { 2 }
                    ],
                )
                .unwrap();
        }
        rows.push(e);
    }
    seed(&c, &f.0, &rows);
    for (descending, first) in [(false, "item-0.txt"), (true, "item-2.txt")] {
        c.project(
            1,
            &ViewOptions {
                sort: SortKey::Tags,
                descending,
                grouping: EntryGrouping::Mixed,
                ..Default::default()
            },
            None,
            0,
        )
        .unwrap();
        assert_eq!(c.page(1, 0).unwrap()[0].entry.name, first);
        let all: Vec<_> = (0..300)
            .step_by(DIRECTORY_PAGE)
            .flat_map(|i| c.page(1, i).unwrap())
            .collect();
        assert_eq!(all.len(), 300);
        assert_eq!(
            all.iter()
                .map(|r| r.id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            300
        );
    }
    writer.execute_batch("BEGIN;UPDATE tag SET name='Aardvark' WHERE id=1;UPDATE state SET revision=revision+1;COMMIT").unwrap();
    assert!(c.poll_tag_sort());
    c.project(
        1,
        &ViewOptions {
            sort: SortKey::Tags,
            grouping: EntryGrouping::Mixed,
            ..Default::default()
        },
        None,
        0,
    )
    .unwrap();
    assert_eq!(c.page(1, 0).unwrap()[1].entry.name, "item-2.txt");
    c.project(
        1,
        &ViewOptions {
            sort: SortKey::Created,
            ..Default::default()
        },
        None,
        0,
    )
    .unwrap();
    assert_eq!(c.page(1, 0).unwrap()[0].entry.name, "item-0.txt");
}

#[test]
fn directory_sort_tag_uri_never_turns_unc_into_a_relative_profile() {
    assert!(uri(Path::new(r"\\?\UNC\server\share\tags.sqlite3")).is_err());
    assert!(uri(Path::new(r"\\?\unc\server\share\tags.sqlite3")).is_err());
    assert!(uri(Path::new(r"\\server\share\tags.sqlite3")).is_err());
    assert_eq!(
        uri(Path::new(r"\\?\C:\owned\tags.sqlite3")).unwrap(),
        if cfg!(windows) { "file:%5C%5C%3F%5CC:%5Cowned%5Ctags.sqlite3?mode=ro" } else { "file:C:/owned/tags.sqlite3?mode=ro" }
    );
}
