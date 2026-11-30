//! Actual Client/actor/catalog/native resolver tests. Owned TEMP fixtures only.
//! No fabricated updates, profile access, GUI, input, clipboard or file execution.
use super::*;
use std::fs;

struct Probe {
    base: PathBuf,
    client: Client,
    reply: SyncSender<DirectoryUpdate>,
    rx: Receiver<DirectoryUpdate>,
    ticket: Ticket,
    view: ViewSummary,
    rows: Vec<DirectoryRow>,
}
impl Probe {
    fn open(name: &str) -> Self {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!("fm-r30-capture-selection-{name}-{}-{nonce}", std::process::id()));
        assert!(!base.exists());
        fs::create_dir_all(base.join("root")).unwrap();
        fs::create_dir(base.join("owned-tags")).unwrap();
        for name in ["a-owned.txt", "b-owned.txt", "c-owned.txt", "d-owned.txt"] {
            fs::write(base.join("root").join(name), b"FilesMate owned capture-selection fixture.\n").unwrap();
        }
        let root = fm_platform_windows::locate(&base.join("root")).unwrap();
        let client = Client::start_with_tag_catalog(base.join("cache"), Some(base.join("owned-tags"))).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket = Ticket { session: 3031, lane: Lane::Directory, generation: 1 };
        client.send(Command::Open { ticket, path: root.path.clone(), expected: Some(root.id),
            cancel: Cancel::default(), reply: reply.clone() }).unwrap();
        let deadline = Instant::now() + Duration::from_secs(6);
        let view = loop {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("owned root deadline") {
                DirectoryUpdate::View(v) if v.ticket == ticket && v.rows == 4 && v.state == LoadState::Complete => break v,
                DirectoryUpdate::Error { message, .. } => panic!("root failed: {message}"),
                _ => {},
            }
        };
        assert_eq!(view.root_file.as_ref(), Some(&root));
        let mut probe = Self { base, client, reply, rx, ticket, view, rows: Vec::new() };
        probe.client.send(Command::Page { ticket, revision: probe.view.revision, start: 0 }).unwrap();
        loop {
            let event = probe.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("actual page deadline");
            probe.observe(&event);
            match event {
                DirectoryUpdate::Page { ticket: actual, revision, query_generation: 0, start: 0, rows }
                    if actual == ticket && revision == probe.view.revision => { probe.rows = rows; break; }
                DirectoryUpdate::PageDeferred { ticket: actual, revision, start: 0 } if actual == ticket => {
                    probe.client.send(Command::Page { ticket, revision, start: 0 }).unwrap();
                }
                _ => {},
            }
        }
        assert_eq!(probe.rows.len(), 4);
        for row in &probe.rows {
            assert_eq!(row.entry.file, fm_platform_windows::locate(&row.entry.file.path).unwrap());
        }
        // The initial Page schedules real metadata. Let that unrelated work finish
        // before testing selection-only changes under one stable data revision.
        while probe.view.metadata.pending != 0 {
            let event = probe.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("native metadata deadline");
            probe.observe(&event);
        }
        assert_eq!(probe.view.metadata.failed, 0);
        assert_eq!(probe.view.selection_revision, 0);
        println!("owned_fixture={}", probe.base.display());
        probe
    }
    fn observe(&mut self, event: &DirectoryUpdate) {
        match event {
            DirectoryUpdate::View(v) if v.ticket == self.ticket => {
                assert_eq!(v.revision, self.view.revision, "selection changed data revision");
                assert_eq!(v.rows, 4); assert_eq!(v.state, LoadState::Complete);
                self.view = v.clone();
            }
            DirectoryUpdate::Metadata { ticket, revision, query_generation, status, .. }
                if *ticket == self.ticket && self.view.ticket == *ticket
                    && self.view.revision == *revision
                    && self.view.query_generation == *query_generation => {
                self.view.metadata = *status;
            }
            DirectoryUpdate::Error { ticket, message } if *ticket == self.ticket => panic!("actor error: {message}"),
            DirectoryUpdate::Rejected { ticket, message, .. } if *ticket == self.ticket => panic!("selection rejected: {message}"),
            _ => {},
        }
    }
    fn select(&self, indices: Vec<usize>, expected: u64) {
        self.client.send(Command::Select { ticket: self.ticket, revision: self.view.revision,
            selection: SelectionCommand::Indices { indices, mode: SelectionMode::Replace,
                expected_selection_revision: expected }, primary: None }).unwrap();
    }
    fn await_selection(&mut self, expected: u64) {
        let deadline = Instant::now() + Duration::from_secs(6);
        while self.view.selection_revision != expected {
            let event = self.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("selection snapshot deadline");
            self.observe(&event);
        }
    }
    fn start_capture(&self, request: u64, expected: u64, one: Option<RowId>) -> Receiver<DirectoryUpdate> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.client.send(Command::CaptureSelection { ticket: self.ticket, revision: self.view.revision,
            expected_selection_revision: expected,
            request, one, reply }).unwrap();
        rx
    }
    fn result(&self, rx: &Receiver<DirectoryUpdate>, request: u64) -> Result<Vec<LocatedFile>, String> {
        // Deliberately do NOT drain self.rx: a later View is queued/unobserved.
        match rx.recv_timeout(Duration::from_secs(6)).expect("actual capture deadline") {
            DirectoryUpdate::Captured { ticket, request: actual, result } => {
                assert_eq!(ticket, self.ticket); assert_eq!(actual, request); result
            }
            _ => panic!("unexpected capture reply"),
        }
    }
    fn expected(&self, indices: &[usize]) -> Vec<LocatedFile> {
        let mut files = indices.iter().map(|i| self.rows[*i].entry.file.clone()).collect::<Vec<_>>();
        files.sort_by(|a,b| a.path.cmp(&b.path)); files
    }
}
impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.client.send(Command::Close(self.ticket.session));
        let _ = &self.reply;
        // Retain the bounded owned fixture; no recursive deletion in test Drop.
    }
}

#[test]
fn r30_capture_selection_rejects_same_count_new_members_before_late_view_and_accepts_fresh() {
    let mut p = Probe::open("group");
    p.select(vec![0,1], 0); p.await_selection(1);
    assert_eq!(p.view.selected, 2);
    let old_revision = p.view.revision;
    // Both commands use the same FIFO Client. Select changes actual actor state
    // first; we deliberately do not consume its View before receiving Capture.
    p.select(vec![2,3], 1);
    let stale = p.start_capture(1, 1, None);
    let result = p.result(&stale, 1);
    assert_eq!(p.view.selection_revision, 1, "test accidentally observed the new View");
    assert!(result.is_err(), "stale group snapshot captured newer same-count members: {result:?}");
    assert_eq!(result.unwrap_err(), "captured source selection changed; no partial operation");
    p.await_selection(2);
    assert_eq!(p.view.selected, 2); assert_eq!(p.view.revision, old_revision);
    let fresh = p.start_capture(2, 2, None);
    let mut actual = p.result(&fresh, 2).unwrap(); actual.sort_by(|a,b|a.path.cmp(&b.path));
    assert_eq!(actual, p.expected(&[2,3]));
    // Preserve the existing unversioned Capture contract for non-drag callers.
    let (reply, rx) = mpsc::sync_channel(1);
    p.client.send(Command::Capture { ticket: p.ticket, revision: old_revision, request: 3, one: None, reply }).unwrap();
    let mut legacy = p.result(&rx, 3).unwrap(); legacy.sort_by(|a,b|a.path.cmp(&b.path));
    assert_eq!(legacy, p.expected(&[2,3]));
}

#[test]
fn r30_capture_selection_one_requires_fresh_version_and_preserves_dispatch_snapshot() {
    let mut p = Probe::open("one");
    p.select(vec![0], 0);
    let stale = p.start_capture(4, 0, Some(p.rows[1].id));
    assert_eq!(p.result(&stale, 4).unwrap_err(), "captured source selection changed; no partial operation");
    assert_eq!(p.view.selection_revision, 0, "test consumed the queued selection View");
    p.await_selection(1);
    let fresh = p.start_capture(5, 1, Some(p.rows[1].id));
    // A later user selection cannot replace the already frozen one-row capture.
    // This does not claim deterministic native-completion overlap; either valid
    // ordering must return the dispatch row, never the newly selected group.
    p.select(vec![2], 1);
    assert_eq!(p.result(&fresh, 5).unwrap(), p.expected(&[1]));
    p.await_selection(2); assert_eq!(p.view.selected, 1);
    let current = p.start_capture(6, 2, None);
    assert_eq!(p.result(&current, 6).unwrap(), p.expected(&[2]));
}
