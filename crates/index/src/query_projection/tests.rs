use super::*;
use fm_contracts::{Entry, EntryDetails, FileId, LocatedFile};
use fm_query::{conditions::Conditions, syntax::Flags};
use crate::guarded_sql::{Connection};
use rusqlite::{params};

fn db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.create_collation("FM_NATURAL", fm_directory::catalog::natural)
        .unwrap();
    crate::search_features::register_functions(&db).unwrap();
    db.create_scalar_function(
        "fm_regex",
        3,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8
            | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let pattern: String = ctx.get(0)?;
            let case: i64 = ctx.get(1)?;
            let text: String = ctx.get(2)?;
            let regex = regex::RegexBuilder::new(&pattern)
                .case_insensitive(case == 0)
                .build()
                .map_err(|error| rusqlite::Error::UserFunctionError(Box::new(error)))?;
            Ok(regex.is_match(&text))
        },
    )
    .unwrap();
    db.execute_batch("CREATE TABLE entry(id INTEGER PRIMARY KEY,parent TEXT,root TEXT,epoch INTEGER,json TEXT,namekey TEXT,pathkey TEXT,pathtext TEXT,scopepath TEXT,ext TEXT,dir INTEGER,size INTEGER,modified INTEGER,identity TEXT,refresh INTEGER); CREATE TABLE roots(path TEXT,epoch INTEGER); CREATE TABLE results(session INTEGER,ordinal INTEGER,id INTEGER); INSERT INTO roots VALUES ('sample-root',1);").unwrap();
    db
}
fn add(
    db: &Connection,
    id: u64,
    parent: &str,
    name: &str,
    dir: bool,
    size: u64,
    details: EntryDetails,
) {
    let path = format!("{parent}\\{name}");
    let date = fm_platform_windows::local_midnight_utc(2026, 9, 28).unwrap() as u64 + 36_000_000;
    let entry = Entry {
        file: LocatedFile {
            id: FileId {
                volume: 1,
                object: id,
            },
            path: path.clone().into(),
        },
        name: name.into(),
        is_dir: dir,
        is_link: false,
        size,
        modified_ms: date,
        details,
    };
    let ext = std::path::Path::new(&path)
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    db.execute(
        "INSERT INTO entry VALUES (?1,?2,'sample-root',1,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,0)",
        params![
            id,
            scope_key(Path::new(parent)),
            serde_json::to_string(&entry).unwrap(),
            name.to_lowercase(),
            path.to_lowercase(),
            path,
            scope_key(Path::new(&path)),
            ext,
            dir,
            size,
            date,
            format!("1:{id}")
        ],
    )
    .unwrap();
}
fn project(
    db: &Connection,
    q: &SearchQuery,
    scope: Scope,
    category: &Category,
    sort: SearchSort,
    features: &SearchFeatures,
) -> Vec<u64> {
    let p = Projection::compile(
        q,
        category,
        sort,
        "dir DESC,",
        scope,
        Path::new(r"E:\samples"),
        "",
        features,
    )
    .unwrap();
    db.execute("DELETE FROM results", []).unwrap();
    db.execute(
        &p.insert_sql(),
        rusqlite::params_from_iter(p.bound_values(1).unwrap()),
    )
    .unwrap();
    db.prepare("SELECT id FROM results ORDER BY ordinal")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}
fn all() -> Category {
    Category::defaults().remove(0)
}
#[test]
fn legacy_result_samples_and_errors_match_recorded_old_behaviors() {
    let db = db();
    add(
        &db,
        1,
        r"D:\资料",
        "年度报告.pdf",
        false,
        20 * 1024 * 1024,
        Default::default(),
    );
    for (text, expected) in [
        ("报告 ext:pdf size:10mb..30mb dm:2026-09-28", true),
        ("报告 !ext:pdf", false),
        ("音乐 | 报告", true),
        ("年度 报告", true),
        ("\"年度 报告\"", false),
        ("*.pdf", true),
        ("*.docx", false),
        ("file: ext:pdf;docx", true),
        ("file:*.pdf", true),
        ("folder:", false),
        (r"parent:D:\资料", true),
        (r"D:\资料", true),
        ("dm:2026-09-28..2026-09-28", true),
        ("dm:2026-09-27", false),
        ("size:>20mb", false),
        ("size:>=20mb", true),
        ("!!年度", false),
    ] {
        let q = SearchQuery {
            text: text.into(),
            ..Default::default()
        };
        assert_eq!(
            !project(
                &db,
                &q,
                Scope::Global,
                &all(),
                SearchSort::default(),
                &SearchFeatures::default()
            )
            .is_empty(),
            expected,
            "{text}"
        );
    }
    for text in [
        "| report",
        "report |",
        "\"report",
        "!",
        "! report",
        "size:20mb..10mb",
        "size:999999999999999999999999999999999tb",
        "ext:",
        "dm:2026-09-28..2026-09-01",
        "content:password",
        "name:report",
        "type:dir",
        "date:2026-09-28",
        "size:1KiB",
        "parent:E:",
    ] {
        assert!(
            SearchQuery {
                text: text.into(),
                ..Default::default()
            }
            .compile()
            .is_err(),
            "{text}"
        );
    }
}
#[test]
fn conditions_categories_and_hidden_identity_filter_whole_or_sets_before_pagination() {
    let db = db();
    for i in 0..451 {
        add(
            &db,
            i + 1,
            r"E:\samples",
            &format!("report{i}.pdf"),
            false,
            i,
            Default::default(),
        );
    }
    add(
        &db,
        900,
        r"E:\samples\child",
        "report900.pdf",
        false,
        900,
        Default::default(),
    );
    add(
        &db,
        901,
        r"E:\samples-backup",
        "report901.pdf",
        false,
        901,
        Default::default(),
    );
    let q = SearchQuery {
        text: "report | unrelated".into(),
        conditions: Conditions {
            size: ">120".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut features = SearchFeatures::default();
    features.hidden.push(FileId {
        volume: 1,
        object: 451,
    });
    let custom = Category::custom("pdf-only", "PDF", ".pdf").unwrap();
    let sort = SearchSort {
        column: SortColumn::Size,
        descending: true,
    };
    let ids = project(&db, &q, Scope::Directory, &custom, sort, &features);
    assert_eq!(ids.len(), 329);
    assert_eq!(ids[0], 450);
    assert_eq!(ids[200], 250);
    let left: std::collections::HashSet<_> = ids[..200].iter().collect();
    assert!(ids[200..].iter().all(|id| !left.contains(id)));
    let subtree = project(&db, &q, Scope::Subtree, &custom, sort, &features);
    assert_eq!(subtree[0], 900);
    assert!(!subtree.contains(&901));
    let global = project(&db, &q, Scope::Global, &custom, sort, &features);
    assert_eq!(global[0], 901);
    db.execute("UPDATE entry SET refresh=-1 WHERE id=901", [])
        .unwrap();
    db.execute("UPDATE entry SET epoch=0 WHERE id=900", [])
        .unwrap();
    let fresh = project(&db, &q, Scope::Global, &custom, sort, &features);
    assert!(!fresh.contains(&900));
    assert!(!fresh.contains(&901));
}
#[test]
fn regex_constraints_and_match_path_are_independent() {
    let db = db();
    add(
        &db,
        1,
        r"E:\samples",
        "report.pdf",
        false,
        2048,
        Default::default(),
    );
    add(
        &db,
        2,
        r"E:\samples",
        "report.txt",
        false,
        2048,
        Default::default(),
    );
    let mut q = SearchQuery {
        text: "^report".into(),
        flags: Flags {
            regex: true,
            ..Default::default()
        },
        conditions: Conditions {
            extensions: "PDF".into(),
            ..Default::default()
        },
    };
    assert_eq!(
        project(
            &db,
            &q,
            Scope::Directory,
            &all(),
            SearchSort::default(),
            &SearchFeatures::default()
        ),
        vec![1]
    );
    q = SearchQuery {
        text: "samples".into(),
        ..Default::default()
    };
    assert!(
        project(
            &db,
            &q,
            Scope::Directory,
            &all(),
            SearchSort::default(),
            &SearchFeatures::default()
        )
        .is_empty()
    );
    q.flags.match_path = true;
    assert_eq!(
        project(
            &db,
            &q,
            Scope::Directory,
            &all(),
            SearchSort::default(),
            &SearchFeatures::default()
        )
        .len(),
        2
    );
}
#[test]
fn extended_order_uses_numeric_metadata_unknown_last_and_stable_identity_ties() {
    let db = db();
    add(
        &db,
        1,
        r"E:\samples\z10",
        "same.pdf",
        false,
        1,
        EntryDetails {
            verification: Default::default(),
            created_ms: Some(2),
            accessed_ms: Some(20),
            attributes: Some(4),
        },
    );
    add(
        &db,
        2,
        r"E:\samples\Z2",
        "same.pdf",
        false,
        1,
        EntryDetails {
            verification: Default::default(),
            created_ms: Some(10),
            accessed_ms: Some(10),
            attributes: Some(16),
        },
    );
    add(
        &db,
        3,
        r"E:\samples\z1",
        "same.pdf",
        false,
        1,
        Default::default(),
    );
    let q = SearchQuery::default();
    for (column, descending, expected) in [
        (SortColumn::Created, false, vec![1, 2, 3]),
        (SortColumn::Created, true, vec![2, 1, 3]),
        (SortColumn::Accessed, false, vec![2, 1, 3]),
        (SortColumn::Attributes, true, vec![2, 1, 3]),
        (SortColumn::Location, false, vec![3, 2, 1]),
        (SortColumn::FullPath, false, vec![3, 2, 1]),
    ] {
        assert_eq!(
            project(
                &db,
                &q,
                Scope::Global,
                &all(),
                SearchSort { column, descending },
                &SearchFeatures::default()
            ),
            expected
        );
    }
    for column in SortColumn::AVAILABLE {
        let first = project(
            &db,
            &q,
            Scope::Global,
            &all(),
            SearchSort {
                column,
                descending: false,
            },
            &SearchFeatures::default(),
        );
        let again = project(
            &db,
            &q,
            Scope::Global,
            &all(),
            SearchSort {
                column,
                descending: false,
            },
            &SearchFeatures::default(),
        );
        assert_eq!(first, again);
        assert_eq!(first.len(), 3);
    }
    for column in [SortColumn::Priority] {
        assert!(
            order_clause(
                SearchSort {
                    column,
                    descending: false
                },
                "dir DESC,"
            )
            .is_err()
        );
    }
}
#[test]
fn wildcard_surrogates_and_sql_parameters_do_not_widen_queries() {
    let db = db();
    add(&db, 1, r"E:\samples", "😀", false, 1, Default::default());
    add(
        &db,
        2,
        r"E:\samples",
        "a' OR 1=1 --",
        false,
        1,
        Default::default(),
    );
    for (text, expected) in [
        ("?", vec![]),
        ("??", vec![1]),
        ("\"a' OR 1=1 --\"", vec![2]),
    ] {
        assert_eq!(
            project(
                &db,
                &SearchQuery {
                    text: text.into(),
                    ..Default::default()
                },
                Scope::Global,
                &all(),
                SearchSort::default(),
                &SearchFeatures::default()
            ),
            expected
        );
    }
}

#[test]
fn all_grouping_sort_direction_combinations_order_the_complete_result_set() {
    let db = db();
    for (id, name, is_dir, size) in [
        (1, "name20.pdf", false, 20),
        (2, "name10", true, 10),
        (3, "name30.pdf", false, 30),
        (4, "name40", true, 40),
    ] {
        add(
            &db,
            id,
            r"E:\samples",
            name,
            is_dir,
            size,
            Default::default(),
        );
    }
    for group in ["dir DESC,", "", "dir ASC,"] {
        for column in SortColumn::AVAILABLE {
            for descending in [false, true] {
                let p = Projection::compile(
                    &SearchQuery::default(),
                    &all(),
                    SearchSort { column, descending },
                    group,
                    Scope::Global,
                    Path::new(r"E:\samples"),
                    "",
                    &SearchFeatures::default(),
                )
                .unwrap();
                db.execute("DELETE FROM results", []).unwrap();
                db.execute(
                    &p.insert_sql(),
                    rusqlite::params_from_iter(p.bound_values(1).unwrap()),
                )
                .unwrap();
                let ids: Vec<u64> = db
                    .prepare("SELECT id FROM results ORDER BY ordinal")
                    .unwrap()
                    .query_map([], |r| r.get(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect();
                let first_page: Vec<u64> = db
                    .prepare("SELECT id FROM results ORDER BY ordinal LIMIT 2 OFFSET 0")
                    .unwrap()
                    .query_map([], |r| r.get(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect();
                let second_page: Vec<u64> = db
                    .prepare("SELECT id FROM results ORDER BY ordinal LIMIT 2 OFFSET 2")
                    .unwrap()
                    .query_map([], |r| r.get(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect();
                assert_eq!(
                    [first_page, second_page].concat(),
                    ids,
                    "{group}/{column:?}/{descending}"
                );
                let kinds: Vec<_> = ids.iter().map(|id| id % 2 == 0).collect();
                if group == "dir DESC," {
                    assert_eq!(kinds, vec![true, true, false, false]);
                }
                if group == "dir ASC," {
                    assert_eq!(kinds, vec![false, false, true, true]);
                }
                if group.is_empty() && column == SortColumn::Size {
                    assert_eq!(
                        kinds,
                        if descending {
                            vec![true, false, false, true]
                        } else {
                            vec![true, false, false, true]
                        }
                    );
                }
            }
        }
    }
    assert!(order_clause(SearchSort::default(), "dir DESC; DROP TABLE entry;").is_err());
}

#[test]
fn legacy_source_corpus_matches_or_is_explicitly_refused_without_silent_reinterpretation() {
    // Optional migration fixture must not prevent unrelated native tests compiling.
    // This test still fails explicitly if selected without its original corpus.
    let corpus_path=std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/parallel/search/legacy-compatibility-corpus.json");
    let corpus_bytes=std::fs::read_to_string(corpus_path).expect("Original legacy compatibility corpus is required for this test; fixture was not migrated");
    let corpus: Vec<serde_json::Value> = serde_json::from_str(&corpus_bytes)
    .unwrap();
    let refused = [
        "word_unicode",
        "greek_block",
        "class_subtraction",
        "class_intersection",
        "dot_utf16",
    ];
    let deferred: [&str; 0] = [];
    let (mut matched, mut guarded, mut rejected, mut known_differences) = (0, 0, 0, 0);
    for case in corpus {
        let id = case["id"].as_str().unwrap();
        let query = SearchQuery {
            text: case["query"].as_str().unwrap().into(),
            flags: Flags {
                match_case: case["match_case"].as_bool().unwrap(),
                regex: case["regex"].as_bool().unwrap(),
                ..Default::default()
            },
            ..Default::default()
        };
        if refused.contains(&id) {
            let error = query.compile().unwrap_err();
            assert!(error.contains("旧正则不支持兼容转换"), "{id}: {error}");
            guarded += 1;
            continue;
        }
        if case["expected"].is_null() {
            assert!(query.compile().is_err(), "{id}");
            rejected += 1;
            continue;
        }
        let db = db();
        add(
            &db,
            1,
            r"E:\samples",
            case["name"].as_str().unwrap(),
            false,
            1,
            Default::default(),
        );
        let found = !project(
            &db,
            &query,
            Scope::Global,
            &all(),
            SearchSort::default(),
            &SearchFeatures::default(),
        )
        .is_empty();
        let old = case["expected"].as_bool().unwrap();
        if deferred.contains(&id) {
            assert_ne!(
                found, old,
                "Remove resolved exception {id}; do not keep a stale mismatch."
            );
            assert!(fm_query::syntax::compatibility_notice(&query.text, query.flags).is_some());
            known_differences += 1;
        } else {
            assert_eq!(found, old, "{id}");
            matched += 1;
        }
    }
    assert_eq!(
        (matched, guarded, rejected, known_differences),
        (27, 5, 6, 0)
    );
}
#[test]
fn raw_wildcard_fields_preserve_original_utf16_count_and_literal_casing() {
    let db = db();
    add(&db, 1, r"E:\samples", "İ", false, 1, Default::default());
    add(&db, 2, r"E:\samples", "İx", false, 1, Default::default());
    for (text, expected) in [("?", vec![1]), ("??", vec![2]), ("İ?", vec![2])] {
        assert_eq!(
            project(
                &db,
                &SearchQuery {
                    text: text.into(),
                    ..Default::default()
                },
                Scope::Global,
                &all(),
                SearchSort::default(),
                &SearchFeatures::default()
            ),
            expected
        );
    }
}

#[test]
fn verified_ordinal_literal_cases_use_raw_fields_without_changing_the_index_actor() {
    let db = db();
    for (id, name) in [(1, "K"), (2, "K"), (3, "k"), (4, "Σ"), (5, "σ"), (6, "ς")] {
        add(&db, id, r"E:\samples", name, false, 1, Default::default());
    }
    for (text, expected) in [("k", vec![1, 3]), ("K", vec![2]), ("σ", vec![6, 4, 5])] {
        let actual = project(
            &db,
            &SearchQuery {
                text: text.into(),
                ..Default::default()
            },
            Scope::Global,
            &all(),
            SearchSort::default(),
            &SearchFeatures::default(),
        );
        let actual: std::collections::HashSet<_> = actual.into_iter().collect();
        assert_eq!(actual, expected.into_iter().collect());
    }
}

#[test]
fn system_hidden_visibility_covers_scope_ancestry_and_independent_identity_exclusions() {
    let db=db();
    let attr=|value|EntryDetails{attributes:value,..Default::default()};
    add(&db,1,r"E:\samples","regular.txt",false,1,attr(Some(0)));
    add(&db,2,r"E:\samples","hidden.txt",false,1,attr(Some(2)));
    add(&db,3,r"E:\samples","system.txt",false,1,attr(Some(4)));
    add(&db,4,r"E:\samples","unknown.txt",false,1,attr(None));
    add(&db,5,r"E:\samples",".dot.txt",false,1,attr(Some(0)));
    add(&db,6,r"E:\samples","secret",true,0,attr(Some(0x12)));
    add(&db,7,r"E:\samples\secret","inside.txt",false,1,attr(Some(0)));
    add(&db,8,r"E:\samples","secret-sibling",true,0,attr(Some(0x10)));
    add(&db,9,r"E:\samples\secret-sibling","outside.txt",false,1,attr(Some(0)));
    let original:Vec<String>=db.prepare("SELECT json FROM entry ORDER BY id").unwrap().query_map([],|r|r.get(0)).unwrap().map(Result::unwrap).collect();
    let q=SearchQuery::default();let sort=SearchSort::default();
    let mut f=SearchFeatures{show_hidden:false,..Default::default()};
    let mut local=project(&db,&q,Scope::Directory,&all(),sort,&f);local.sort();
    assert_eq!(local,vec![1,3,4,5,8]);
    let mut subtree=project(&db,&q,Scope::Subtree,&all(),sort,&f);subtree.sort();
    assert_eq!(subtree,vec![1,3,4,5,8,9]);
    assert_eq!(project(&db,&q,Scope::Global,&all(),sort,&f).len(),6);
    f.hidden=vec![FileId{volume:1,object:1}];
    assert!(!project(&db,&q,Scope::Subtree,&all(),sort,&f).contains(&1));
    f.show_hidden=true;
    let restored=project(&db,&q,Scope::Global,&all(),sort,&f);
    assert!(restored.contains(&2)&&restored.contains(&6)&&restored.contains(&7));
    assert!(!restored.contains(&1));
    let p=Projection::compile(&q,&all(),sort,"",Scope::Subtree,Path::new(r"E:\samples\secret"),"",
        &SearchFeatures{show_hidden:false,..Default::default()}).unwrap();
    db.execute("DELETE FROM results",[]).unwrap();
    db.execute(&p.insert_sql(),rusqlite::params_from_iter(p.bound_values(1).unwrap())).unwrap();
    assert_eq!(db.query_row("SELECT id FROM results",[],|r|r.get::<_,u64>(0)).unwrap(),7);
    let after:Vec<String>=db.prepare("SELECT json FROM entry ORDER BY id").unwrap().query_map([],|r|r.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(after,original,"visibility must not mutate attributes or stored entries");
}

#[path = "ranking_tests.rs"]
mod ranking_tests;
