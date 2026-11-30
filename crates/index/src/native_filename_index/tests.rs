use super::*;

fn snapshot_with(nodes: Vec<Node>) -> Snapshot {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    let tx = db.transaction().unwrap();
    let mut writer = NodeWriter::new(&tx).unwrap();
    for node in &nodes {
        writer.insert(node).unwrap();
    }
    drop(writer);
    finish_postings(&tx).unwrap();
    write_state(
        &tx,
        &State {
            root: PathBuf::from(r"X:\"),
            root_id: 1,
            source: Source::Directory,
            checkpoint: None,
            revision: 1,
            indexed_entries: None,
        },
    )
    .unwrap();
    tx.commit().unwrap();
    Snapshot(db, PostingLayout::Rows)
}

fn leaf(id: u64, parent: u64, name: &str, attributes: u32) -> Node {
    Node {
        id,
        parent,
        name: name.into(),
        attributes,
    }
}

#[test]
fn literal_name_results_cover_case_multilingual_and_single_character_queries() {
    let snapshot = snapshot_with(vec![
        leaf(2, 1, "REPORT-2026.PDF", 0),
        leaf(3, 1, "研究报告.md", 0),
        leaf(4, 1, "rapo_epor_re.docx", 0),
        leaf(5, 1, "O'Brien 100%.txt", 0),
        leaf(6, 1, "restart", 0),
    ]);
    assert_eq!(
        snapshot
            .search("report", 50)
            .unwrap()
            .iter()
            .map(|m| m.name.as_os_str())
            .collect::<Vec<_>>(),
        ["REPORT-2026.PDF"]
    );
    assert_eq!(snapshot.search("报告", 50).unwrap()[0].name, "研究报告.md");
    assert_eq!(snapshot.search("研", 50).unwrap()[0].name, "研究报告.md");
    assert_eq!(
        snapshot.search("100%", 50).unwrap()[0].name,
        "O'Brien 100%.txt"
    );
    assert!(snapshot.search("br_en", 50).unwrap().is_empty());
    assert!(snapshot.search("raport", 50).unwrap().is_empty());
}

#[test]
fn filters_apply_before_the_first_page_limit_and_cancel_leaves_the_reader_reusable() {
    let snapshot = snapshot_with(vec![leaf(2, 1, "abc.txt", 0), leaf(3, 1, "abc.pdf", 0)]);
    let hits = snapshot
        .search_filtered(
            "abc",
            1,
            |hit| hit.path.extension().unwrap() == "pdf",
            || false,
        )
        .unwrap();
    assert_eq!(hits[0].name, "abc.pdf");
    assert!(snapshot.search("", 50).unwrap().is_empty());
    let filtered = snapshot
        .search_filtered(
            "",
            1,
            |hit| hit.path.extension().unwrap() == "pdf",
            || false,
        )
        .unwrap();
    assert_eq!(filtered[0].name, "abc.pdf");
    assert!(
        snapshot
            .search_filtered("abc", 50, |_| true, || true)
            .is_err()
    );
    assert_eq!(snapshot.search("abc", 50).unwrap().len(), 2);
}

#[test]
fn cancelling_a_running_scan_restores_the_sqlite_reader() {
    let snapshot = snapshot_with(
        (2..1024)
            .map(|id| leaf(id, 1, &format!("sample-{id}.txt"), 0))
            .collect(),
    );
    let mut called = false;
    let cancelled = snapshot.search_filtered(
        "",
        50,
        |_| false,
        move || {
            let was_called = called;
            called = true;
            was_called
        },
    );
    assert!(cancelled.is_err());
    assert_eq!(
        snapshot.search("sample-123.txt", 1).unwrap()[0].name,
        "sample-123.txt"
    );
}

#[test]
fn short_queries_find_padded_suffixes_without_duplicate_rows() {
    let snapshot = snapshot_with(vec![leaf(2, 1, "abc abcdef-abc", 0), leaf(3, 1, "ab", 0)]);
    assert_eq!(snapshot.search("abc", 50).unwrap().len(), 1);
    assert_eq!(snapshot.search("ab", 50).unwrap().len(), 2);
    assert_eq!(snapshot.search("abcdef", 50).unwrap().len(), 1);
}

#[test]
fn compact_visit_finds_unique_two_byte_terms_across_block_boundaries() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("live/schema.sql")).unwrap();
    let tx = db.transaction().unwrap();
    let mut writer = postings::Writer::new(&tx, true).unwrap();
    let nodes = [
        (2, "QQa QQb.txt"),
        (3, "suffix-qq"),
        (4095, "must-not-match-qx.txt"),
        (4096, "Qq.txt"),
        (8193, "unrelated.txt"),
        (8194, "K"),
        (8195, "K"),
        (8196, "memo-K"),
    ];
    for (id, name) in nodes {
        let folded = fold(name);
        let override_name = (!name.eq_ignore_ascii_case(&folded)).then_some(folded.as_str());
        tx.execute("INSERT INTO nodes (id, parent, name, folded, attributes, name_hash)
                    VALUES (?1, 1, ?2, ?3, 0, 0)",
            params![id, name.as_bytes(), override_name]).unwrap();
        writer.add(id, &folded).unwrap();
    }
    writer.finish().unwrap();
    drop(writer);
    write_state(&tx, &State {
        root: PathBuf::from(r"X:\"),
        root_id: 1,
        source: Source::Directory,
        checkpoint: None,
        revision: 7,
        indexed_entries: None,
    }).unwrap();
    tx.commit().unwrap();
    let snapshot = Snapshot(db, PostingLayout::Compact);
    let mut names = Vec::new();
    let revision = snapshot.visit_filtered("qQ", |entry| {
        names.push(entry.name);
        true
    }, || false).unwrap();
    assert_eq!(revision, 7);
    assert_eq!(names, ["QQa QQb.txt", "suffix-qq", "Qq.txt"]);
    assert_eq!(snapshot.visit_filtered("qz", |_| panic!("unexpected match"), || false).unwrap(), 7);
    let mut short = Vec::new();
    let (revision, complete) = snapshot.visit_filtered_until(
        "K", std::time::Instant::now() + std::time::Duration::from_secs(1),
        |entry| { short.push(entry.name); true }, || false,
    ).unwrap();
    assert_eq!((revision, complete), (7, true));
    assert_eq!(short, ["K", "K", "memo-K"]);
}

#[test]
fn timed_visit_preserves_matches_and_releases_the_read_snapshot() {
    use std::time::{Duration, Instant};
    let snapshot = snapshot_with(vec![leaf(2, 1, "alpha.txt", 0), leaf(3, 1, "beta.txt", 0)]);
    let deadline = Instant::now() + Duration::from_millis(250);
    let mut names = Vec::new();
    let (revision, complete) = snapshot.visit_filtered_until("a", deadline, |entry| {
        names.push(entry.name);
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1));
        true
    }, || false).unwrap();
    assert_eq!((revision, complete), (1, false));
    assert_eq!(names, ["alpha.txt"]);
    assert_eq!(snapshot.search("a", 50).unwrap().len(), 2);

    let many = snapshot_with((2..1024).map(|id| leaf(id, 1, &format!("memo-{id}.txt"), 0)).collect());
    let deadline = Instant::now() + Duration::from_millis(250);
    let mut started = false;
    let (revision, complete) = many.visit_filtered_until("z", deadline, |_| {
        panic!("the scan has no matching files");
    }, move || {
        if started {
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1));
        }
        started = true;
        false
    }).unwrap();
    assert_eq!((revision, complete), (1, false));
}

#[test]
fn directory_renames_resolve_paths_without_touching_child_postings() {
    let mut snapshot = snapshot_with(vec![
        leaf(2, 1, "Original", DIRECTORY),
        leaf(3, 2, "subdir", DIRECTORY),
        leaf(4, 3, "project note.txt", 0),
        leaf(5, 5, "caseless invalid.txt", 0),
    ]);
    let tx = snapshot.0.transaction().unwrap();
    delete_node(&tx, 2, "original").unwrap();
    NodeWriter::new(&tx)
        .unwrap()
        .insert(&leaf(2, 1, "Renamed", DIRECTORY))
        .unwrap();
    tx.commit().unwrap();
    assert_eq!(
        snapshot.search("project", 1).unwrap()[0].path,
        PathBuf::from(r"X:\Renamed\subdir\project note.txt")
    );
    assert!(snapshot.search("invalid", 5).unwrap().is_empty());
    assert!(snapshot.search("original", 5).unwrap().is_empty());
}
