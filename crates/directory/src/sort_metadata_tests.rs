//! Real catalog SQL/metadata regressions. No native read is needed for cached rows.
use super::*;

pub(crate) struct Fixture(pub PathBuf);
impl Fixture {
    pub(crate) fn new(label: &str) -> Self {
        let root = std::env::var_os("FM_DIRECTORY_SORT_TEST_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("filesmate-directory-sort-fixtures"));
        assert!(root.is_absolute());
        let owned = root.join(format!(
            "fm-directory-sort-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert!(owned.starts_with(&root));
        fs::create_dir_all(&owned).unwrap();
        Self(owned)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(
            self.0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("fm-directory-sort-")
        );
        let _ = fs::remove_dir_all(&self.0);
    }
}
pub(crate) fn tag_writer(root: &Path) -> Connection {
    fs::create_dir_all(root.join("metadata-v1")).unwrap();
    let db = Connection::open(root.join("metadata-v1/tags.sqlite3")).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL;CREATE TABLE state(singleton INTEGER PRIMARY KEY,revision INTEGER NOT NULL);INSERT INTO state VALUES(1,1);CREATE TABLE tag(id INTEGER PRIMARY KEY,name TEXT,name_key TEXT,color INTEGER,position INTEGER);CREATE TABLE file(identity TEXT PRIMARY KEY,located TEXT);CREATE TABLE assignment(file_key TEXT,tag_id INTEGER,PRIMARY KEY(file_key,tag_id));PRAGMA application_id=1179472967;PRAGMA user_version=1;").unwrap();
    for (id, name, position) in [(1, "Group 10", 0), (2, "Group 2", 1), (3, "Alpha", 2)] {
        db.execute(
            "INSERT INTO tag VALUES(?1,?2,?2,0,?3)",
            params![id, name, position],
        )
        .unwrap();
    }
    db
}
pub(crate) fn entry(id: u64, path: PathBuf, directory: bool) -> Entry {
    Entry {
        file: LocatedFile {
            id: FileId {
                volume: 1,
                object: id,
            },
            path,
        },
        name: format!("item-{id}.txt"),
        is_dir: directory,
        is_link: false,
        size: id,
        modified_ms: id,
        details: EntryDetails {
            created_ms: Some(id),
            accessed_ms: Some(id),
            attributes: Some(id as u32),
            ..Default::default()
        },
    }
}
pub(crate) fn seed(c: &Catalog, root: &Path, entries: &[Entry]) -> RowId {
    let parent = c.open_panel_entry(1, &entry(1, root.into(), true)).unwrap();
    for e in entries {
        let kind = if e.is_dir {
            String::new()
        } else {
            e.file
                .path
                .extension()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        };
        c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![parent.0,raw(&e.file.path),raw(Path::new(&e.name)),e.name,e.name.to_lowercase(),kind,
                e.file.id.volume as i64,e.file.id.object as i64,e.is_dir,e.is_link,e.size as i64,e.modified_ms as i64,
                serde_json::to_string(&e.details).unwrap(),state_text(&LoadState::Complete)]).unwrap();
    }
    parent
}
fn names(c: &mut Catalog, key: SortKey, descending: bool) -> Vec<String> {
    let options = ViewOptions {
        sort: key,
        descending,
        grouping: EntryGrouping::Mixed,
        ..Default::default()
    };
    let (count, _, _, _) = c.project(1, &options, None, 0).unwrap();
    (0..count)
        .step_by(DIRECTORY_PAGE)
        .flat_map(|start| c.page(1, start).unwrap())
        .map(|r| r.entry.name)
        .collect()
}
fn samples(root: &Path) -> Vec<Entry> {
    [
        (2, "z10.txt", "B", 30, 300, Some(30), Some(90), Some(32)),
        (3, "a2.bin", "C", 10, 100, Some(10), Some(70), Some(2)),
        (4, "a10.rs", "A", 20, 200, Some(20), Some(80), Some(16)),
        (
            5,
            "unknown.dat",
            "E",
            9999,
            9999,
            Some(9999),
            Some(9999),
            Some(64),
        ),
        (6, "absent.txt", "D", 0, 0, None, None, None),
    ]
    .into_iter()
    .map(
        |(id, name, folder, size, modified, created, accessed, attributes)| {
            let mut e = entry(id, root.join(folder).join(name), false);
            e.name = name.into();
            e.size = size;
            e.modified_ms = modified;
            e.details.created_ms = created;
            e.details.accessed_ms = accessed;
            e.details.attributes = attributes;
            if id == 5 {
                e.details.verification = EntryVerification::Failed("owned denied value".into());
            }
            e
        },
    )
    .collect()
}

#[test]
fn directory_sort_all_cached_fields_and_unknown_tails_use_real_values() {
    let f = Fixture::new("cached");
    let mut c = Catalog::open(Path::new(":memory:")).unwrap();
    seed(&c, &f.0, &samples(&f.0));
    for (key, asc, desc) in [
        (
            SortKey::Name,
            vec!["a2.bin", "a10.rs", "absent.txt", "unknown.dat", "z10.txt"],
            vec!["z10.txt", "unknown.dat", "absent.txt", "a10.rs", "a2.bin"],
        ),
        (
            SortKey::Size,
            vec!["absent.txt", "a2.bin", "a10.rs", "z10.txt", "unknown.dat"],
            vec!["z10.txt", "a10.rs", "a2.bin", "absent.txt", "unknown.dat"],
        ),
        (
            SortKey::Modified,
            vec!["absent.txt", "a2.bin", "a10.rs", "z10.txt", "unknown.dat"],
            vec!["z10.txt", "a10.rs", "a2.bin", "absent.txt", "unknown.dat"],
        ),
        (
            SortKey::Created,
            vec!["a2.bin", "a10.rs", "z10.txt", "absent.txt", "unknown.dat"],
            vec!["z10.txt", "a10.rs", "a2.bin", "absent.txt", "unknown.dat"],
        ),
        (
            SortKey::Accessed,
            vec!["a2.bin", "a10.rs", "z10.txt", "absent.txt", "unknown.dat"],
            vec!["z10.txt", "a10.rs", "a2.bin", "absent.txt", "unknown.dat"],
        ),
        (
            SortKey::Attributes,
            vec!["a2.bin", "a10.rs", "z10.txt", "absent.txt", "unknown.dat"],
            vec!["z10.txt", "a10.rs", "a2.bin", "absent.txt", "unknown.dat"],
        ),
        (
            SortKey::Type,
            vec!["a2.bin", "unknown.dat", "a10.rs", "absent.txt", "z10.txt"],
            vec!["absent.txt", "z10.txt", "a10.rs", "unknown.dat", "a2.bin"],
        ),
        (
            SortKey::Extension,
            vec!["a2.bin", "unknown.dat", "a10.rs", "absent.txt", "z10.txt"],
            vec!["absent.txt", "z10.txt", "a10.rs", "unknown.dat", "a2.bin"],
        ),
        (
            SortKey::Location,
            vec!["a10.rs", "z10.txt", "a2.bin", "absent.txt", "unknown.dat"],
            vec!["unknown.dat", "absent.txt", "a2.bin", "z10.txt", "a10.rs"],
        ),
        (
            SortKey::FullPath,
            vec!["a10.rs", "z10.txt", "a2.bin", "absent.txt", "unknown.dat"],
            vec!["unknown.dat", "absent.txt", "a2.bin", "z10.txt", "a10.rs"],
        ),
    ] {
        for _ in 0..2 {
            assert_eq!(names(&mut c, key, false), asc, "{key:?} ASC");
            assert_eq!(names(&mut c, key, true), desc, "{key:?} DESC");
        }
    }
    // None stays None, zero remains a real epoch, and cached paths need not exist.
    let absent =
        c.db.query_row("SELECT id FROM node WHERE name='absent.txt'", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap();
    assert_eq!(c.entry(RowId(absent)).unwrap().details.created_ms, None);
    assert_eq!(c.entry(RowId(absent)).unwrap().modified_ms, 0);
    assert_eq!(
        c.db.query_row("SELECT count(*) FROM node", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        6
    );
    assert!(!f.0.join("A").exists());
}

#[test]
fn optional_directory_sort_uses_native_flags_and_unicode_length() {
    let fixture = Fixture::new("optional-fields");
    let mut catalog = Catalog::open(Path::new(":memory:")).unwrap();
    let rows: Vec<_> = [(2, "丙a", Some(0x4003)), (3, "abc", Some(0x824)), (4, "A", Some(0)),
        (5, "absent", None), (6, "z", Some(2049))].into_iter().map(|(id, name, attributes)| {
        let mut row = entry(id, fixture.0.join(name), false);
        row.name = name.into();
        row.details.attributes = attributes;
        row.details.verification = if id == 6 { EntryVerification::Failed("replaced".into()) }
            else { EntryVerification::DirectorySnapshot };
        row
    }).collect();
    seed(&catalog, &fixture.0, &rows);
    assert_eq!(names(&mut catalog, SortKey::NameLength, false), ["A", "z", "丙a", "abc", "absent"]);
    assert_eq!(names(&mut catalog, SortKey::NameLength, true), ["absent", "abc", "丙a", "A", "z"]);
    assert_eq!(names(&mut catalog, SortKey::PathLength, false), ["A", "z", "丙a", "abc", "absent"]);
    for (key, first) in [(SortKey::ReadOnly, "丙a"), (SortKey::Compressed, "abc"),
        (SortKey::Hidden, "丙a"), (SortKey::System, "abc"),
        (SortKey::ArchiveFlag, "abc"), (SortKey::Encrypted, "丙a")] {
        let asc = names(&mut catalog, key, false);
        assert_eq!(asc[2], first);
        assert_eq!(&asc[3..], ["absent", "z"]);
        let desc = names(&mut catalog, key, true);
        assert_eq!(desc[0], first);
        assert_eq!(&desc[3..], ["absent", "z"]);
    }
}

#[test]
fn directory_sort_unknown_retained_values_have_stable_tail_both_directions() {
    let f = Fixture::new("unknown");
    let mut c = Catalog::open(Path::new(":memory:")).unwrap();
    let mut rows = Vec::new();
    for (id, name, state, value) in [
        (2, "known", EntryVerification::HandleVerified, 50),
        (3, "unknown2", EntryVerification::DirectorySnapshot, 9000),
        (4, "unknown10", EntryVerification::Failed("owned".into()), 1),
    ] {
        let mut e = entry(id, f.0.join(name), false);
        e.name = name.into();
        e.size = value;
        e.modified_ms = value;
        e.details.created_ms = Some(value);
        e.details.accessed_ms = Some(value);
        e.details.attributes = Some(value as u32);
        e.details.verification = state;
        rows.push(e);
    }
    seed(&c, &f.0, &rows);
    for key in [
        SortKey::Size,
        SortKey::Modified,
        SortKey::Created,
        SortKey::Accessed,
        SortKey::Attributes,
    ] {
        for descending in [false, true] {
            assert_eq!(
                names(&mut c, key, descending),
                ["known", "unknown2", "unknown10"]
            );
        }
    }
}

#[test]
fn directory_sort_metadata_only_changes_invalidate_ordering() {
    let f = Fixture::new("metadata");
    for field in [SortKey::Created, SortKey::Accessed, SortKey::Attributes] {
        let mut c = Catalog::open(Path::new(":memory:")).unwrap();
        seed(&c, &f.0, &samples(&f.0));
        let row =
            c.db.query_row("SELECT id FROM node WHERE name='z10.txt'", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap();
        let expected = c.entry(RowId(row)).unwrap();
        let mut exact = expected.clone();
        match field {
            SortKey::Created => exact.details.created_ms = Some(1),
            SortKey::Accessed => exact.details.accessed_ms = Some(1),
            _ => exact.details.attributes = Some(1),
        }
        let (_, changed) = c
            .apply_metadata(RowId(row), &expected, Ok(exact))
            .unwrap()
            .unwrap();
        assert!(changed, "{field:?} must invalidate a metadata sort");
        assert_eq!(names(&mut c, field, false)[0], "z10.txt");
    }
}

#[test]
fn directory_sort_orders_whole_query_before_two_windows_and_keeps_natural_ties() {
    let f = Fixture::new("paging");
    let mut c = Catalog::open(Path::new(":memory:")).unwrap();
    let rows: Vec<_> = (0..300)
        .map(|n| {
            let mut e = entry(n + 2, f.0.join(format!("item-{n}.txt")), false);
            e.name = format!("item-{n}.txt");
            e.details.created_ms = Some(300 - n);
            e
        })
        .collect();
    seed(&c, &f.0, &rows);
    let mut options = ViewOptions {
        query: Some("item-".into()),
        sort: SortKey::Created,
        grouping: EntryGrouping::Mixed,
        ..Default::default()
    };
    let (_, total, _, _) = c.project(1, &options, None, 0).unwrap();
    assert_eq!(total, 300);
    assert_eq!(c.page(1, 0).unwrap()[0].entry.name, "item-299.txt");
    options.query_offset = MAX_PAGE;
    c.project(1, &options, None, 0).unwrap();
    let tail = c.page(1, 0).unwrap();
    assert_eq!(tail.len(), 100);
    assert_eq!(tail[0].entry.name, "item-99.txt");
    assert_eq!(tail.last().unwrap().entry.name, "item-0.txt");
    c.db.execute(
        "UPDATE node SET details=json_set(details,'$.created_ms',5) WHERE parent IS NOT NULL",
        [],
    )
    .unwrap();
    options.query_offset = 0;
    c.project(1, &options, None, 0).unwrap();
    assert_eq!(c.page(1, 0).unwrap()[2].entry.name, "item-2.txt");
}

#[test]
fn directory_sort_unknown_is_after_known_across_folder_groups() {
    let f = Fixture::new("groups");
    let mut c = Catalog::open(Path::new(":memory:")).unwrap();
    let mut folder = entry(2, f.0.join("folder"), true);
    folder.name = "folder".into();
    folder.details.created_ms = None;
    let mut file = entry(3, f.0.join("file"), false);
    file.name = "file".into();
    seed(&c, &f.0, &[folder, file]);
    for descending in [false, true] {
        c.project(
            1,
            &ViewOptions {
                sort: SortKey::Created,
                descending,
                ..Default::default()
            },
            None,
            0,
        )
        .unwrap();
        let rows = c.page(1, 0).unwrap();
        assert_eq!(rows[0].entry.name, "file");
        assert_eq!(rows[1].entry.name, "folder");
    }
}

#[test]
fn directory_sort_access_only_snapshot_change_is_retained_without_retrying_failed_metadata() {
    for failed in [false, true] {
        let f = Fixture::new("access-observation");
        let root = f.0.join("files");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("item.txt"), b"owned access-time fixture").unwrap();
        let mut c = Catalog::open(&f.0.join("catalog.sqlite")).unwrap();
        let parent = c.open_panel(1, &root).unwrap();
        c.scan(parent, &Cancel::default()).unwrap();
        c.project(1, &ViewOptions::default(), None, 0).unwrap();
        let row = c.page(1, 0).unwrap()[0].id;
        if failed {
            let mut details = c.entry(row).unwrap().details;
            details.verification = EntryVerification::Failed("owned terminal denial".into());
            c.db.execute(
                "UPDATE node SET details=? WHERE id=?",
                params![serde_json::to_string(&details).unwrap(), row.0],
            )
            .unwrap();
        }
        let before = c.entry(row).unwrap();
        let changed_access = before.details.accessed_ms.unwrap_or(0) + 1;
        c.select(1, SelectionCommand::One { row, toggle: false })
            .unwrap();
        let stage = prepare_scan(
            c.entry(parent).unwrap(),
            f.0.join("snapshot.sqlite"),
            &Cancel::default(),
            || {},
        )
        .unwrap();
        let db = Connection::open(&stage.file).unwrap();
        db.execute("UPDATE stage SET details=json_set(details,'$.verification','DirectorySnapshot','$.accessed_ms',?)",[changed_access]).unwrap();
        drop(db);
        let changed = c.apply_scan(parent, stage, &Cancel::default()).unwrap();
        let after = c.entry(row).unwrap();
        assert_eq!(after.file, before.file);
        assert_eq!(changed, !failed);
        if failed {
            assert_eq!(after.details, before.details);
            assert!(!c.pending_metadata(parent).unwrap());
        } else {
            assert_eq!(after.details.accessed_ms, Some(changed_access));
            assert!(after.details.verification.pending());
            assert!(c.pending_metadata(parent).unwrap());
        }
        c.project(1, &ViewOptions::default(), None, 0).unwrap();
        assert!(c.page(1, 0).unwrap()[0].selected);
    }
}

#[test]
fn subtree_search_matches_direct_order_and_paging_for_every_sort() {
    let fixture = Fixture::new("subtree-sort");
    let _tags = tag_writer(&fixture.0);
    let mut catalog = Catalog::open_with_tag_catalog(
        Path::new(":memory:"), Some(fixture.0.clone()),
    ).unwrap();
    let mut entries = samples(&fixture.0);
    for (i, item) in entries.iter_mut().enumerate() {
        item.name = format!("苏一-{i}.txt");
    }
    entries.push(entry(42, fixture.0.join("other.txt"), false));
    seed(&catalog, &fixture.0, &entries);
    for sort in SortKey::ALL {
        for descending in [false, true] {
            let mut options = ViewOptions {
                query: Some("苏一".into()),
                show_hidden: true,
                sort,
                descending,
                ..Default::default()
            };
            catalog.project(1, &options, None, 0).unwrap();
            let names = |c: &Catalog| c.page(1, 0).unwrap().into_iter()
                .map(|row| row.entry.name).collect::<Vec<_>>();
            let expected = names(&catalog);
            assert_eq!(expected.len(), entries.len() - 1);
            options.query_subtree = true;
            for offset in [0, 1] {
                options.query_offset = offset;
                catalog.project(1, &options, None, 0)
                    .unwrap_or_else(|e| panic!("{sort:?} descending={descending}: {e}"));
                assert_eq!(names(&catalog), expected[offset..], "{sort:?} descending={descending}");
            }
        }
    }
}

#[test]
fn folder_filters_precede_sort_count_and_page_even_with_a_blank_keyword() {
    let fixture = Fixture::new("folder-conditions");
    let _tags = tag_writer(&fixture.0);
    let mut catalog = Catalog::open_with_tag_catalog(Path::new(":memory:"), Some(fixture.0.clone())).unwrap();
    let entries: Vec<_> = ["苏一-10.PNG", "苏一-2.png", "苏一-3.jpg", "苏二.png", "苏一.txt", "苏一.png"]
        .iter().enumerate().map(|(i,name)| {
            let mut file = entry(20+i as u64, fixture.0.join(name), i == 5);
            file.name = name.to_string();
            file.size = (i as u64+1)*1_048_576;
            file
        }).collect();
    seed(&catalog, &fixture.0, &entries);
    let images = fm_query::categories::Builtin::Images;
    let mut snapshot = SearchSnapshot::default();
    snapshot.category = SearchCategorySnapshot {
        id: images.id().into(), builtin: Some(images.id().into()), name: images.label().into(),
        ..Default::default()
    };
    for query_subtree in [false, true] {
        let mut options = ViewOptions {
            query: Some("苏一".into()), query_subtree, show_hidden: true, sort: SortKey::Size,
            descending: true, search: Some(snapshot.clone()), ..Default::default()
        };
        let mut check = |options:&ViewOptions, expected:&[&str]| {
            let (rows,total,_,_) = catalog.project(1, options, None, 0).unwrap();
            assert_eq!(rows,expected.len().saturating_sub(options.query_offset));
            assert_eq!(total, expected.len());
            let names = catalog.page(1,0).unwrap().into_iter().map(|r|r.entry.name).collect::<Vec<_>>();
            assert_eq!(names, &expected[options.query_offset.min(expected.len())..]);
        };
        check(&options,&["苏一-3.jpg", "苏一-2.png", "苏一-10.PNG"]);
        options.search.as_mut().unwrap().conditions.extensions="png".into();
        options.query_offset=1;
        check(&options,&["苏一-2.png", "苏一-10.PNG"]);
        options.query_offset=0;
        options.search.as_mut().unwrap().conditions.size=">1mb".into();
        check(&options,&["苏一-2.png"]);
        options.query=Some(String::new());
        check(&options,&["苏二.png","苏一-2.png"]);
        options.search.as_mut().unwrap().hidden.push(entries[3].file.id);
        check(&options,&["苏一-2.png"]);
        options.search.as_mut().unwrap().conditions.modified="7days".into();
        check(&options,&[]);
        options.search=None;
        options.query=Some("苏二".into());
        check(&options,&["苏二.png"]);
    }
}
