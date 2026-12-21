use super::*;
pub(super) fn panel() -> Panel {
    let (reply, _) = mpsc::sync_channel(1);
    Panel {
        published_branch_stamp: None,
        branch_projection: None,
        browse_ready: None,
        first_content_notified: false,
        disclosure:None,
        cache_epoch: 1,
        metadata: Default::default(),
        empty_check:None,scan_epoch: 1,
        sort_waiting: false,
        ticket: Ticket {
            session: 1,
            lane: Lane::Directory,
            generation: 1,
        },
        root: RowId(1),
        path: PathBuf::new(),
        reply,
        cancel: Cancel::default(),
        options: ViewOptions::default(),
        revision: 2,
        selection_revision:0,memory_revision:0,refresh_revision:0,recent_pages:Default::default(),
        query_generation: 3,
        anchor: None,
        index: 0,
        dirty: false,
        page_preempt_spent:Arc::new(AtomicBool::new(false)),projection_dirty: false,
        projected_total: 0,
        unknown: 0,
        running: false,
        state: LoadState::Complete,
        issues: 0,
        preview_changed: false,
        last_publish: Instant::now(),
        publish_urgent: false,
        pending: None,
        primary: None,
        file_focus: None,
        dead: false,
        exhaustive: false,
        restore: None,
        task_error: None,
        inflight: HashMap::new(),reuse_expansion:false,first_structure:false,watch_recursive:false,presentation_visible:true,foreground_view_sent:false,has_cached_content:false,coalescing:false,publication_budget:Default::default(),last_scan_progress:Instant::now(),coverage:Default::default(),lease_coverage:Default::default(),provisional:None,provisional_active:false,provisional_publish_pending:false,provisional_watch_generation:None,
    }
}
#[test]
fn admission_binding_rejects_every_obsolete_generation_and_cancel() {
    let mut p = panel();
    let b = Binding::new(&p);
    assert!(b.matches(&p));
    p.ticket.generation += 1;
    assert!(!b.matches(&p));
    p.ticket.generation -= 1;
    p.revision += 1;
    assert!(!b.matches(&p));
    p.revision -= 1;
    p.query_generation += 1;
    assert!(!b.matches(&p));
    p.query_generation -= 1;
    p.scan_epoch += 1;
    assert!(!b.matches(&p));
    p.scan_epoch -= 1;
    assert!(b.matches(&p));
    p.cancel.cancel();
    assert!(!b.matches(&p));
}

#[test]
fn admission_operation_publications_are_page_and_frame_bounded() {
    let mut pending = std::collections::VecDeque::new();
    for i in 0..DIRECTORY_OPERATION_LIMIT {
        let file = LocatedFile {
            path: PathBuf::from(format!("C:/{}-{i}", "long-path".repeat(500))),
            id: FileId {
                volume: 1,
                object: i as u64,
            },
        };
        let entry = Entry {
            file: file.clone(),
            name: format!("file-{i}"),
            is_dir: false,
            is_link: false,
            size: 19,
            modified_ms: 0,
            details: EntryDetails::default(),
        };
        pending.push_back(RowMetadata {
            row: RowId(i as i64),
            expected: file,
            entry,
            available: true,
            state: LoadState::Unknown,
        });
    }
    let p = panel();
    let mut publication = Publication {
        binding: Binding::new(&p),
        rows: pending,
    };
    let mut total = 0;
    while !publication.rows.is_empty() {
        let rows = publication.next_page();
        assert!(!rows.is_empty());
        assert!(rows.len() <= DIRECTORY_PAGE);
        total += rows.len();
        let event = DirectoryUpdate::Metadata {
            ticket: p.ticket,
            revision: p.revision,
            query_generation: p.query_generation,
            rows,
            status: Default::default(),
            selection_size: Default::default(),
        };
        assert!(serde_json::to_vec(&event).unwrap().len() <= MAX_FRAME_BYTES);
    }
    assert_eq!(total, DIRECTORY_OPERATION_LIMIT);
}
