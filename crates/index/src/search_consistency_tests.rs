//! Small, isolated search-backend regressions. Fixtures stay in the test temp root.
use super::*;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};

struct Fixture(PathBuf);
impl Fixture {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fm-search-consistency-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(path.join("root")).unwrap();
        std::fs::write(path.join("root/hit.txt"), b"isolated search fixture").unwrap();
        Self(path)
    }
}

fn receive(rx: &Receiver<DirectoryUpdate>) -> DirectoryUpdate {
    let event = rx
        .recv_timeout(Duration::from_secs(15))
        .expect("actor response");
    assert!(
        !matches!(event, DirectoryUpdate::Error { .. }),
        "unexpected error: {event:?}"
    );
    event
}

#[test]
fn stale_invalid_options_leave_current_query_and_page_unchanged() {
    let fixture = Fixture::new("stale");
    let root = fixture.0.join("root");
    let file = fm_platform_windows::locate(&root.join("hit.txt")).unwrap();
    let client = Client::start(fixture.0.join("cache")).unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket = Ticket {
        session: 61001,
        lane: Lane::Directory,
        generation: 1,
    };
    client
        .send(Command::Search {
            ticket,
            path: root,
            expected: None,
            scope: Scope::Directory,
            options: ViewOptions {
                query: Some("hit".into()),
                ..Default::default()
            },
            query_generation: 3,
            cancel: Cancel::default(),
            reply: reply.clone(),
        })
        .unwrap();
    let current = loop {
        if let DirectoryUpdate::View(view) = receive(&rx) {
            if view.ticket == ticket
                && view.query_generation == 3
                && view.total == 1
                && matches!(view.state, LoadState::Complete)
            {
                break view;
            }
        }
    };
    let obsolete = ViewOptions {
        query: Some("[".into()),
        query_regex: true,
        ..Default::default()
    };
    assert!(fm_query::syntax::parse_with("[", query_flags(&obsolete)).is_err());
    client
        .send(Command::Directory(DirectoryCommand::Options {
            ticket,
            query_generation: 2,
            options: obsolete,
        }))
        .unwrap();
    // FIFO barrier: this page is handled only after the obsolete options.
    client
        .send(Command::Directory(DirectoryCommand::Page {
            ticket,
            revision: current.revision,
            start: 0,
        }))
        .unwrap();
    loop {
        match receive(&rx) {
            DirectoryUpdate::View(view) => {
                assert_eq!(view.query_generation, 3);
                assert_eq!(view.revision, current.revision);
                assert_eq!(view.total, 1);
            }
            DirectoryUpdate::Page {
                ticket: got,
                revision,
                query_generation,
                start,
                rows,
            } => {
                assert_eq!(got, ticket);
                assert_eq!(revision, current.revision);
                assert_eq!(query_generation, 3);
                assert_eq!(start, 0);
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].entry.file.id, file.id);
                break;
            }
            _ => {}
        }
    }
    println!(
        "EVIDENCE stale_generation=2 current_generation=3 revision={} total=1 page_identity_unchanged=true no_error=true",
        current.revision
    );
    client
        .send(Command::Directory(DirectoryCommand::Close(ticket.session)))
        .unwrap();
    drop(client);
    drop(reply);
}

fn seeded(label: &str) -> (Fixture, Store, Panel) {
    let fixture = Fixture::new(label);
    let root = fixture.0.join("root");
    let mut store = Store::open(&fixture.0.join("cache")).unwrap();
    let bound = fm_platform_windows::locate(&root).unwrap();
    let entry = fm_platform_windows::inspect(&root.join("hit.txt")).unwrap();
    store
        .db
        .execute(
            "INSERT INTO roots(path,entry,epoch,state) VALUES(?,?,1,'complete')",
            params![raw(&root), serde_json::to_string(&bound).unwrap()],
        )
        .unwrap();
    {
        let tx = store.db.transaction().unwrap();
        entry_ingest::entry(&tx, &entry, &root, 1).unwrap();
        tx.commit().unwrap();
    }
    let (reply, _rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let mut panel = Panel {
        bound_root: Some(bound),
        preview_signature: None,
        ticket: Ticket {
            session: 61002,
            lane: Lane::Directory,
            generation: 1,
        },
        path: root,
        scope: Scope::Directory,
        options: ViewOptions {
            query: Some("hit".into()),
            ..Default::default()
        },
        query_generation: 1,
        cancel: Cancel::default(),
        reply,
        revision: 0,
        selection_revision: 0,
        total: 0,
        primary: None,
        preview_changed: false,
        dirty: true,
        anchor: 0,
        anchor_row: None,
        last: Instant::now(),
        cancelled: false,
        restore: None,
    };
    store.build(&mut panel, true).unwrap();
    let row = store.rows(&panel, 0).unwrap()[0].id;
    store
        .db
        .execute(
            "INSERT INTO selected VALUES(?,?)",
            params![panel.ticket.session as i64, row.0],
        )
        .unwrap();
    panel.primary = Some(row);
    panel.dirty = true;
    (fixture, store, panel)
}

fn snapshot(panel: &Panel) -> (usize, u64, Option<RowId>, bool, bool) {
    (
        panel.total,
        panel.revision,
        panel.primary,
        panel.preview_changed,
        panel.dirty,
    )
}

fn assert_preserved(store: &Store, panel: &Panel, before: (usize, u64, Option<RowId>, bool, bool)) {
    assert_eq!(
        snapshot(panel),
        before,
        "panel state must publish only after commit"
    );
    assert!(
        store.db.is_autocommit(),
        "failed rebuild must end its transaction"
    );
    let rows = store.rows(panel, 0).unwrap();
    assert_eq!(rows.len(), before.0);
    assert_eq!(rows[0].id, before.2.unwrap());
    assert!(
        rows[0].selected,
        "selection pruning must roll back with results"
    );
    let selected: usize = store
        .db
        .query_row(
            "SELECT count(*) FROM selected WHERE session=?",
            [panel.ticket.session as i64],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(selected, 1);
    println!(
        "EVIDENCE rollback total={} stored={} selected={} revision={} primary_unchanged=true preview_unchanged=true dirty_unchanged=true",
        panel.total,
        rows.len(),
        selected,
        panel.revision
    );
}

#[test]
fn failed_result_insert_preserves_rows_count_revision_and_selection() {
    let (_fixture, store, mut panel) = seeded("insert-abort");
    let before = snapshot(&panel);
    store.db.execute_batch(
        "CREATE TEMP TRIGGER fail_insert BEFORE INSERT ON results BEGIN SELECT RAISE(ABORT,'injected result insert failure'); END;"
    ).unwrap();
    assert!(
        store
            .build(&mut panel, true)
            .unwrap_err()
            .contains("injected result insert failure")
    );
    assert_preserved(&store, &panel, before);
    store.db.execute_batch("DROP TRIGGER fail_insert").unwrap();
    store.build(&mut panel, true).unwrap();
    assert_eq!(panel.revision, before.1 + 1);
    assert_eq!(panel.total, 1);
    assert!(!panel.dirty);
}

#[test]
fn failed_selection_prune_preserves_old_snapshot_after_new_count() {
    let (_fixture, store, mut panel) = seeded("selection-fail");
    let before = snapshot(&panel);
    panel.options.query = Some("absent".into());
    store.db.execute_batch(
        "CREATE TEMP TRIGGER fail_prune AFTER DELETE ON selected BEGIN SELECT RAISE(FAIL,'injected selection prune failure'); END;"
    ).unwrap();
    assert!(
        store
            .build(&mut panel, true)
            .unwrap_err()
            .contains("injected selection prune failure")
    );
    assert_preserved(&store, &panel, before);
}

#[test]
fn failed_commit_preserves_snapshot_and_can_retry() {
    let (_fixture, store, mut panel) = seeded("commit-denied");
    let before = snapshot(&panel);
    panel.options.query = Some("absent".into());
    // Pinned rusqlite represents SQLite's COMMIT operation as Unknown.
    store
        .db
        .authorizer(Some(|context: AuthContext<'_>| {
            if matches!(
                context.action,
                AuthAction::Transaction {
                    operation: TransactionOperation::Unknown
                }
            ) {
                Authorization::Deny
            } else {
                Authorization::Allow
            }
        }))
        .unwrap();
    assert!(store.build(&mut panel, true).is_err());
    store
        .db
        .authorizer(None::<fn(AuthContext<'_>) -> Authorization>)
        .unwrap();
    assert_preserved(&store, &panel, before);
    store.build(&mut panel, true).unwrap();
    assert_eq!(panel.total, 0);
    assert_eq!(panel.revision, before.1 + 1);
    assert_eq!(panel.primary, None);
    assert!(panel.preview_changed);
    assert!(!panel.dirty);
    assert!(store.rows(&panel, 0).unwrap().is_empty());
}

#[test]
fn failed_rollback_disables_connection_and_reports_explicit_error() {
    let (_fixture, store, mut panel) = seeded("rollback-denied");
    let before = snapshot(&panel);
    panel.options.query = Some("absent".into());
    store
        .db
        .authorizer(Some(|context: AuthContext<'_>| {
            if matches!(
                context.action,
                AuthAction::Transaction {
                    operation: TransactionOperation::Unknown | TransactionOperation::Rollback
                }
            ) {
                Authorization::Deny
            } else {
                Authorization::Allow
            }
        }))
        .unwrap();
    let failure = store.build(&mut panel, true).unwrap_err();
    assert!(failure.contains("rollback failed"), "{failure}");
    assert!(failure.contains("connection disabled"), "{failure}");
    assert_eq!(snapshot(&panel), before);
    assert!(
        store.rows(&panel, 0).is_err(),
        "uncommitted results cannot be exposed"
    );
    assert!(store.build(&mut panel, true).is_err());
    println!(
        "EVIDENCE rollback_failure={failure} subsequent_rows_rejected=true subsequent_build_rejected=true"
    );
}

#[test]
fn cancelled_small_rebuild_preserves_previous_snapshot() {
    let (_fixture, store, mut panel) = seeded("small-cancel");
    let before = snapshot(&panel);
    let cancel = panel.cancel.clone();
    store
        .db
        .create_scalar_function(
            "cancel_rebuild",
            0,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8,
            move |_| {
                cancel.cancel();
                Ok(0i64)
            },
        )
        .unwrap();
    store.db.execute_batch(
        "CREATE TEMP TRIGGER cancel_insert AFTER INSERT ON results BEGIN SELECT cancel_rebuild(); END;"
    ).unwrap();
    assert!(
        store.build(&mut panel, true).is_err(),
        "small statements may never hit the progress hook"
    );
    assert_preserved(&store, &panel, before);
    store
        .db
        .execute_batch("DROP TRIGGER cancel_insert")
        .unwrap();
    panel.cancel = Cancel::default();
    store.build(&mut panel, true).unwrap();
    assert_eq!(panel.revision, before.1 + 1);
}

#[test]
fn expired_small_rebuild_preserves_previous_snapshot() {
    let (_fixture, store, mut panel) = seeded("small-deadline");
    let before = snapshot(&panel);
    store
        .db
        .create_scalar_function(
            "expire_rebuild",
            0,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8,
            |_| {
                thread::sleep(Duration::from_millis(2050));
                Ok(0i64)
            },
        )
        .unwrap();
    store.db.execute_batch(
        "CREATE TEMP TRIGGER slow_insert AFTER INSERT ON results BEGIN SELECT expire_rebuild(); END;"
    ).unwrap();
    assert!(
        store.build(&mut panel, true).is_err(),
        "deadline must be checked before commit"
    );
    assert_preserved(&store, &panel, before);
}

#[test]
fn partially_failed_insert_rolls_back_new_rows_and_preserves_old_identity() {
    let (_fixture, mut store, mut panel) = seeded("partial-insert");
    let before = snapshot(&panel);
    let path = panel.path.join("aaa.txt");
    std::fs::write(&path, b"second isolated file").unwrap();
    let entry = fm_platform_windows::inspect(&path).unwrap();
    {
        let tx = store.db.transaction().unwrap();
        entry_ingest::entry(&tx, &entry, &panel.path, 1).unwrap();
        tx.commit().unwrap();
    }
    panel.options.query = Some("".into());
    store.db.execute_batch(
        "CREATE TEMP TRIGGER fail_partial AFTER INSERT ON results BEGIN SELECT RAISE(FAIL,'injected partial insert failure'); END;"
    ).unwrap();
    assert!(
        store
            .build(&mut panel, true)
            .unwrap_err()
            .contains("injected partial insert failure")
    );
    assert_preserved(&store, &panel, before);
}

#[test]
fn cancelled_sql_progress_rolls_back_and_removes_interrupt_hook() {
    let (_fixture, store, mut panel) = seeded("progress-cancel");
    let before = snapshot(&panel);
    let cancel = panel.cancel.clone();
    store
        .db
        .create_scalar_function(
            "cancel_progress",
            0,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8,
            move |_| {
                cancel.cancel();
                Ok(0i64)
            },
        )
        .unwrap();
    store.db.execute_batch(
        "CREATE TEMP TRIGGER cancel_progress_insert AFTER INSERT ON results BEGIN SELECT cancel_progress(); SELECT count(*) FROM (WITH RECURSIVE steps(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM steps WHERE n<10000) SELECT n FROM steps); END;"
    ).unwrap();
    let failure = store.build(&mut panel, true).unwrap_err();
    assert!(
        failure.contains("interrupt"),
        "must exercise SQL progress cancellation: {failure}"
    );
    assert_preserved(&store, &panel, before);
    store
        .db
        .execute_batch("DROP TRIGGER cancel_progress_insert")
        .unwrap();
    panel.cancel = Cancel::default();
    store.build(&mut panel, true).unwrap();
    assert_eq!(panel.revision, before.1 + 1);
}

#[test]
fn global_context_is_not_a_filesystem_root() {
    let f = Fixture::new("global-context");
    let absent = f.0.join("never-created-context");
    assert!(bind_query_root(Scope::Global, &absent, None, &Cancel::default()).unwrap().is_none());
    assert!(bind_query_root(Scope::Global, Path::new(""), None, &Cancel::default()).unwrap().is_none());
    for scope in [Scope::Directory, Scope::Subtree] {
        assert!(bind_query_root(scope, &absent, None, &Cancel::default()).is_err());
        assert!(bind_query_root(scope, &f.0.join("root"), None, &Cancel::default()).unwrap().is_some());
    }
    let bound = fm_platform_windows::locate(&f.0.join("root")).unwrap();
    assert_eq!(bind_query_root(Scope::Global, &bound.path, Some(bound.id), &Cancel::default()).unwrap(), Some(bound.clone()));
    assert!(bind_query_root(Scope::Global, &absent, Some(bound.id), &Cancel::default()).is_err());
}


// Global category state must reflect only sources capable of contributing rows.
// The fixture, SQLite Projection, worker report publication and final aggregation
// are real. Program entries/launch identities are synthetic; no OS discovery.
fn category_state_options(category: fm_query::categories::Category) -> ViewOptions {
    ViewOptions {
        query: Some("hit".into()),
        search: Some(SearchSnapshot {
            category: SearchCategorySnapshot {
                id: category.id, name: category.name,
                builtin: category.builtin.map(|b| b.id().into()),
                extensions: category.extensions, visible: category.visible,
            },
            ..Default::default()
        }),
        ..Default::default()
    }
}
fn category_state_builtin(kind: fm_query::categories::Builtin) -> ViewOptions {
    category_state_options(fm_query::categories::Category::defaults().into_iter()
        .find(|c| c.builtin == Some(kind)).unwrap())
}
fn category_state_roots(panel: &Panel) -> HashMap<PathBuf, Root> {
    let file = panel.bound_root.clone().unwrap();
    HashMap::from([(file.path.clone(), Root {
        awaiting_receipt: false, scan_cancel: Cancel::default(), build_paused: false,
        recovery: None, backend: None, cursor: None, journal: None,
        last_journal: Instant::now(), file, epoch: 1, state: LoadState::Complete,
        queued: false, issues: 0,
    })])
}
fn category_state_report(panel: &Panel, incomplete: bool) -> fm_platform_windows::program_catalog::Report {
    use fm_platform_windows::program_catalog::*;
    let mut report = Report::default();
    for (i, ext) in ["lnk", "exe", "com", "appref-ms"].into_iter().enumerate() {
        // Name does not match; only an alias can admit these program rows.
        // Even a launch target named hit.txt cannot change the entry's category.
        let id = FileId { volume: 991, object: 900 + i as u64 };
        report.entries.push(Candidate {
            entry: Entry {
                file: LocatedFile { id, path: panel.path.join(format!("Chat.{ext}")) },
                name: format!("Chat.{ext}"), is_dir: false, is_link: ext == "lnk",
                size: 64, modified_ms: 100, details: Default::default(),
            },
            source: Source::UserPrograms,
            launch: Some(LaunchIdentity {
                merge_policy: MergePolicy::Verified, target: id,
                target_path: panel.path.join(format!("target-{i}/hit.txt")),
                arguments: String::new(), working_directory: WorkingDirectory::Inherited,
                show_command: 1, hotkey: 0,
            }),
            aliases: vec!["hit.txt".into()], hidden_parent: false,
        });
    }
    if incomplete { report.issue("synthetic source unavailable"); }
    report
}

#[test]
fn global_category_state_documents_ignore_unrelated_catalog_loading_and_incomplete() {
    use fm_query::categories::Builtin;
    let (_fixture, mut store, mut panel) = seeded("category-state-documents");
    let roots = category_state_roots(&panel);
    panel.scope = Scope::Global;
    panel.options = category_state_builtin(Builtin::Documents);
    // Default worker is loading. Real file projection is already complete.
    store.build(&mut panel, true).unwrap();
    assert_eq!(panel.total, 1);
    assert_eq!(state_with_programs(&store, &panel, &roots), (LoadState::Complete, 0));
    store.programs.publish_test_report(&store.db, category_state_report(&panel, true));
    store.build(&mut panel, true).unwrap();
    let rows = store.rows(&panel, 0).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entry.name, "hit.txt");
    assert!(rows[0].id.0 > 0, "no catalog alias may bypass Documents");
    assert_eq!(state_with_programs(&store, &panel, &roots), (LoadState::Complete, 0));
    panel.options.query = Some("absent-fixture-name".into());
    store.build(&mut panel, true).unwrap();
    assert_eq!(panel.total, 0);
    assert_eq!(state_with_programs(&store, &panel, &roots), (LoadState::Empty, 0));
}

#[test]
fn global_category_state_preserves_file_states_and_issue_counts() {
    use fm_query::categories::Builtin;
    let (_fixture, mut store, mut panel) = seeded("category-state-files");
    let mut roots = category_state_roots(&panel);
    panel.scope = Scope::Global;
    panel.options = category_state_builtin(Builtin::Documents);
    store.programs.publish_test_report(&store.db, category_state_report(&panel, true));
    store.build(&mut panel, true).unwrap();
    for state in [LoadState::Loading, LoadState::Unknown,
        LoadState::Partial("FILE_SCAN_INCOMPLETE".into()),
        LoadState::Failed("FILE_SCAN_FAILED".into()), LoadState::Cancelled,
        LoadState::Complete] {
        let root = roots.get_mut(&panel.path).unwrap();
        root.state = state; root.issues = 7;
        let expected = state_for(&panel, &roots);
        assert_eq!(state_with_programs(&store, &panel, &roots), expected);
    }
    roots.clear();
    assert_eq!(state_with_programs(&store, &panel, &roots), state_for(&panel, &roots));
    panel.cancel.cancel();
    assert_eq!(state_with_programs(&store, &panel, &roots), (LoadState::Cancelled, 0));
}

#[test]
fn global_category_state_catalog_dependencies_and_alias_guards_use_real_projection() {
    use fm_query::categories::{Builtin, Category};
    let (_fixture, mut store, mut panel) = seeded("category-state-matrix");
    let mut roots = category_state_roots(&panel);
    roots.get_mut(&panel.path).unwrap().issues = 7;
    panel.scope = Scope::Global;
    let mut cases: Vec<_> = Category::defaults().into_iter().map(|c| {
        let dependent = matches!(c.builtin, Some(Builtin::All | Builtin::Applications | Builtin::Executables));
        (c, dependent)
    }).collect();
    for (id, extensions, dependent) in [("docs-only", "txt,pdf", false),
        ("links", "lnk", true), ("executables", "exe", true), ("dos", "com", true),
        ("apprefs", "appref-ms", true), ("mixed", "pdf,lnk", true)] {
        cases.push((Category::custom(id, id, extensions).unwrap(), dependent));
    }
    // Same canonicalization as the actual extension predicate, not raw suffix comparison.
    let mut normalized = Category::custom("normalized", "normalized", "exe").unwrap();
    normalized.extensions = vec!["*.EXE".into()];
    cases.push((normalized, true));
    for incomplete in [true, false] {
        store.programs.publish_test_report(&store.db, category_state_report(&panel, incomplete));
        for (category, dependent) in &cases {
            panel.options = category_state_options(category.clone());
            store.build(&mut panel, true).unwrap();
            let rows = store.rows(&panel, 0).unwrap();
            let has_catalog = rows.iter().any(|row| row.id.0 < 0);
            assert_eq!(has_catalog, *dependent, "actual Projection dependency: {}", category.id);
            let got = state_with_programs(&store, &panel, &roots);
            if *dependent && incomplete {
                assert_eq!(got.0, LoadState::Partial("PROGRAM_CATALOG_INCOMPLETE".into()), "{}", category.id);
                assert_eq!(got.1, if category.builtin == Some(Builtin::Applications) {1} else {8});
            } else if !dependent {
                assert_eq!(got, state_for(&panel, &roots), "{}", category.id);
            } else {
                assert!(matches!(got.0, LoadState::Complete | LoadState::Empty));
                assert_eq!(got.1, if category.builtin == Some(Builtin::Applications) {0} else {7});
            }
        }
    }
    // A missing snapshot remains All and must retain the catalog's loading state.
    store.programs = search_features::programs::Worker::default();
    for (category, dependent) in &cases {
        panel.options = category_state_options(category.clone());
        store.build(&mut panel, true).unwrap();
        let got = state_with_programs(&store, &panel, &roots);
        if *dependent {
            assert_eq!(got.0, LoadState::Partial("PROGRAM_CATALOG_LOADING".into()), "{}", category.id);
        } else {
            assert_eq!(got, state_for(&panel, &roots), "{}", category.id);
        }
    }
    panel.options = ViewOptions { query: Some("hit".into()), ..Default::default() };
    assert_eq!(state_with_programs(&store, &panel, &roots).0,
        LoadState::Partial("PROGRAM_CATALOG_LOADING".into()));
    // Rejected/unknown categories must never suppress a possibly relevant source.
    for invalid in ["unknown-builtin", "invalid-custom", "hidden-category"] {
        panel.options = category_state_builtin(Builtin::Documents);
        let category = &mut panel.options.search.as_mut().unwrap().category;
        match invalid {
            "unknown-builtin" => category.builtin = Some("FutureBuiltin".into()),
            "invalid-custom" => {
                category.builtin = None; category.id = "invalid-custom".into();
                category.extensions = vec!["bad/suffix".into()];
            }
            _ => category.visible = false,
        }
        assert!(search_adapter::compile(&panel.options, Scope::Global, &panel.path).is_err());
        assert_eq!(state_with_programs(&store, &panel, &roots).0,
            LoadState::Partial("PROGRAM_CATALOG_LOADING".into()), "{invalid}");
    }
    panel.options = ViewOptions { query: Some("hit".into()), ..Default::default() };
    // Non-global queries never acquire a catalog dependency, even for All.
    for scope in [Scope::Directory, Scope::Subtree] {
        panel.scope = scope;
        assert_eq!(state_with_programs(&store, &panel, &roots), state_for(&panel, &roots));
    }
}

#[test]
fn global_category_projection_retained_and_expired_catalog_states_are_scoped() {
    use fm_query::categories::{Builtin,Category};
    let (_fixture,mut store,mut panel)=seeded("category-state-retained-expired");let mut roots=category_state_roots(&panel);panel.scope=Scope::Global;let at=Instant::now();
    store.programs.publish_test_report_at(&store.db,category_state_report(&panel,false),at);
    let mut unfinished=category_state_report(&panel,false);unfinished.scan_issue("Synthetic program frontier interrupted");
    store.programs.publish_test_report_at(&store.db,unfinished,at+Duration::from_secs(1));
    for reason in ["PROGRAM_CATALOG_RETAINED","PROGRAM_CATALOG_EXPIRED_PARTIAL"] {
        if reason=="PROGRAM_CATALOG_EXPIRED_PARTIAL" {assert!(store.programs.tick_test_at(&store.db,at+search_features::programs::Worker::snapshot_grace_for_test()));}
        roots.get_mut(&panel.path).unwrap().state=LoadState::Complete;
        for category in Category::defaults() {
            let dependent=matches!(category.builtin,Some(Builtin::All|Builtin::Applications|Builtin::Executables));panel.options=category_state_options(category.clone());store.build(&mut panel,true).unwrap();
            let got=state_with_programs(&store,&panel,&roots);
            if dependent {assert_eq!(got.0,LoadState::Partial(reason.into()),"{}",category.id);} else {assert_eq!(got,state_for(&panel,&roots),"{}",category.id);assert!(store.rows(&panel,0).unwrap().iter().all(|row|row.id.0>0));}
        }
        panel.options=category_state_builtin(Builtin::All);store.build(&mut panel,true).unwrap();
        for file_error in [LoadState::Failed("FILE_SCAN_FAILED".into()),LoadState::Partial("FILE_SCAN_INCOMPLETE".into()),LoadState::Cancelled] {
            roots.get_mut(&panel.path).unwrap().state=file_error;assert_eq!(state_with_programs(&store,&panel,&roots).0,state_for(&panel,&roots).0);
        }
        panel.options=category_state_builtin(Builtin::Applications);roots.get_mut(&panel.path).unwrap().state=LoadState::Failed("FILE_SCAN_FAILED".into());store.build(&mut panel,true).unwrap();assert_eq!(state_with_programs(&store,&panel,&roots).0,LoadState::Partial(reason.into()));
        for scope in [Scope::Directory,Scope::Subtree] {panel.scope=scope;assert_eq!(state_with_programs(&store,&panel,&roots),state_for(&panel,&roots));}panel.scope=Scope::Global;
    }
}

#[test]
fn retained_and_expired_snapshot_summaries_advance_view_revision_without_reusing_row_provenance() {
    use fm_query::categories::Builtin;
    let (_fixture,mut store,mut panel)=seeded("catalog-retention-summary-revisions");let roots=category_state_roots(&panel);panel.scope=Scope::Global;panel.options=category_state_builtin(Builtin::Applications);let at=Instant::now();
    store.programs.publish_test_report_at(&store.db,category_state_report(&panel,false),at);panel.dirty=true;
    let DirectoryUpdate::View(first)=summary(&store,&mut panel,&roots).unwrap() else {panic!("view summary required")};
    let old_ids:Vec<_>=store.rows(&panel,0).unwrap().into_iter().map(|r|r.id).collect();assert!(old_ids.len()>1);
    let mut truncated=category_state_report(&panel,false);truncated.entries.truncate(1);truncated.scan_issue("Synthetic interrupted program verification");
    let kept_path=truncated.entries[0].entry.file.path.clone();let stale=store.rows(&panel,0).unwrap().into_iter().find(|row|row.entry.file.path!=kept_path).unwrap().id;
    store.programs.publish_test_report_at(&store.db,truncated,at+Duration::from_secs(1));panel.dirty=true;
    let DirectoryUpdate::View(retained)=summary(&store,&mut panel,&roots).unwrap() else {panic!("view summary required")};
    assert_ne!(retained.revision,first.revision);assert_eq!(retained.ticket,first.ticket);assert_eq!(retained.query_generation,first.query_generation);assert_eq!(retained.state,LoadState::Partial("PROGRAM_CATALOG_RETAINED".into()));
    assert_eq!(store.rows(&panel,0).unwrap().into_iter().map(|r|r.id).collect::<Vec<_>>(),old_ids);
    // Partial projections may retain old selection; the actual capture guard must
    // reject a now-invisible alias rather than act on an old row revision.
    store.db.execute("INSERT INTO selected(session,id) VALUES(?1,?2)",params![panel.ticket.session as i64,stale.0]).unwrap();
    assert!(store.programs.tick_test_at(&store.db,at+search_features::programs::Worker::snapshot_grace_for_test()));panel.dirty=true;
    let DirectoryUpdate::View(expired)=summary(&store,&mut panel,&roots).unwrap() else {panic!("view summary required")};
    assert_ne!(expired.revision,retained.revision);assert_eq!(expired.ticket,first.ticket);assert_eq!(expired.query_generation,first.query_generation);assert_eq!(expired.state,LoadState::Partial("PROGRAM_CATALOG_EXPIRED_PARTIAL".into()));
    assert!(store.rows(&panel,0).unwrap().iter().all(|r|r.id!=stale));assert!(search_features::programs::validate_selection(&store.db,panel.ticket.session as i64).is_err());
}
