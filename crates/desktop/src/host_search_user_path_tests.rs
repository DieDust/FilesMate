//! Real QuickBinding/Session checks; no Browser, worker, native input or file action.
use super::*;

fn bound_projection() -> (Session, Ticket, ViewSummary, DirectoryRow, QuickBinding) {
    let mut session = Session::new(8032, "C:/private-fixture/资料".into());
    let (query, _) = session.begin(Lane::Query);
    let (ticket, _) = session.begin(Lane::Directory);
    let row = DirectoryRow {
        tree_lines: None,
        id: RowId(31),
        entry: Entry {
            file: LocatedFile {
                id: FileId { volume: 4, object: 22 },
                path: "C:/private-fixture/资料/报告.txt".into(),
            },
            name: "报告.txt".into(), is_dir: false, is_link: false,
            size: 1, modified_ms: 0, details: Default::default(),
        },
        depth: 0, expanded: false, selected: true, available: true,
        state: LoadState::Complete,
    };
    let view = ViewSummary {
        ticket, revision: 6, query_generation: query.generation,
        root: RowId(0), root_file: None, rows: 1, total: 1, selected: 1,
        state: LoadState::Complete, issues: 0, unknown: 0, anchor_index: 0,
        preview_changed: false, primary: Some((row.id, row.entry.clone())),
        primary_index: Some(0), cache_epoch: 0, selection_revision: 0,
        memory_revision: 0, cached_rows: vec![(0, row.clone())],
        metadata: Default::default(), selection_size: Default::default(),
    };
    let binding = QuickBinding {
        result: search_ui::ResultIdentity::from_view(&view),
        row: row.id, file: row.entry.file.clone(),
    };
    (session, query, view, row, binding)
}

#[test]
fn cancelled_directory_and_query_tickets_cannot_reactivate_quick_row_on_retry() {
    let (mut session, old_query, view, row, binding) = bound_projection();
    assert_eq!(view.ticket.lane, Lane::Directory, "production views use the directory delivery lane");
    assert!(session.accepts(old_query) && session.accepts(view.ticket));
    assert!(binding.accepts(&session, &view, old_query.generation, &row));
    session.cancel(Lane::Query);
    session.cancel(Lane::Directory);
    assert!(!session.accepts(old_query));
    assert!(!session.accepts(view.ticket));
    assert!(!binding.accepts(&session, &view, old_query.generation, &row));

    let (new_query, _) = session.begin(Lane::Query);
    let (new_directory, _) = session.begin(Lane::Directory);
    let mut replacement = view.clone();
    replacement.ticket = new_directory;
    replacement.query_generation = new_query.generation;
    assert!(!session.accepts(old_query) && !session.accepts(view.ticket));
    assert!(!binding.accepts(&session, &replacement, new_query.generation, &row));
    let fresh = QuickBinding {
        result: search_ui::ResultIdentity::from_view(&replacement),
        row: row.id, file: row.entry.file.clone(),
    };
    assert!(fresh.accepts(&session, &replacement, new_query.generation, &row));
    assert!(!fresh.accepts(&session, &replacement, old_query.generation, &row));
}

#[test]
fn current_directory_ticket_still_requires_revision_query_path_id_and_availability() {
    let (session, query, view, row, binding) = bound_projection();
    assert!(binding.accepts(&session, &view, query.generation, &row));
    let mut new_revision = view.clone();
    new_revision.revision += 1;
    assert!(!binding.accepts(&session, &new_revision, query.generation, &row));
    for change in 0..4 {
        let mut stale = row.clone();
        match change {
            0 => stale.entry.file.path = "C:/private-fixture/资料/同名但别处.txt".into(),
            1 => stale.entry.file.id.object += 1,
            2 => stale.id = RowId(999),
            _ => stale.available = false,
        }
        assert!(!binding.accepts(&session, &view, query.generation, &stale));
    }
}
